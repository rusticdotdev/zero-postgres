//! Test that a connection remains usable after an extended-query server error.
//!
//! Verifies the state machine drains to ReadyForQuery internally,
//! so the next query sees a clean protocol state.

#![cfg(feature = "compio")]
#![allow(clippy::panic_in_result_fn, clippy::shadow_unrelated)]

use zero_postgres::ConnContext;
use zero_postgres::Error;
use zero_postgres::compio::Conn;
#[cfg(feature = "lowlevel")]
use zero_postgres::handler::ForEachHandler;
use zero_postgres::handler::{CollectHandler, ExtendedHandler};
use zero_postgres::protocol::backend::query::{DataRow, RowDescription};

async fn get_conn() -> Result<Conn, Error> {
    let db_url = std::env::var("DATABASE_URL")
        .unwrap_or_else(|_| "postgres://localhost/postgres".to_string());
    Conn::new(db_url.as_str()).await
}

fn assert_nul_rejected<T>(result: Result<T, Error>, field: &str) {
    let err = result.err();
    let expected = format!("NUL byte in {field}");
    assert!(
        matches!(&err, Some(Error::InvalidUsage(message)) if *message == expected),
        "{err:?}"
    );
}

/// Statements the server rejects, with the SQLSTATE each must report.
/// Covers errors raised during Parse (42P01, 42703) and during Execute (22012).
const REJECTED: [(&str, &str); 3] = [
    ("SELECT $1::int FROM missing_table", "42P01"),
    ("SELECT missing_column, $1::int", "42703"),
    ("SELECT 1 / $1::int", "22012"),
];

#[compio::test]
async fn server_errors_leave_connection_usable() -> Result<(), Error> {
    let mut conn = get_conn().await?;

    for (sql, sqlstate) in REJECTED {
        let err = conn.exec_drop(sql, (0_i32,)).await.expect_err(sql);
        assert_eq!(err.sqlstate_code(), Some(sqlstate), "{sql}: {err}");
        let rows: Vec<(i32,)> = conn.exec_collect("SELECT $1::int", (7_i32,)).await?;
        assert_eq!(rows, [(7,)]);
    }

    let err = conn
        .query_drop("SELECT * FROM missing_table")
        .await
        .expect_err("simple query should fail");
    assert_eq!(err.sqlstate_code(), Some("42P01"), "{err}");
    conn.query_drop("SELECT 1").await?;

    let err = conn
        .exec_portal("SELECT $1::int4", ("abc",), async |_portal| {
            Ok::<_, Error>(())
        })
        .await
        .expect_err("bind should fail");
    assert_eq!(err.sqlstate_code(), Some("22P02"), "{err}");
    assert!(!conn.is_broken());
    let rows: Vec<(i32,)> = conn.exec_collect("SELECT $1::int", (8_i32,)).await?;
    assert_eq!(rows, [(8,)]);
    Ok(())
}

#[compio::test]
async fn nul_byte_rejection_leaves_connection_usable() -> Result<(), Error> {
    let mut conn = get_conn().await?;

    assert_nul_rejected(conn.query_drop("SELECT 1\0; SELECT 2").await, "query");
    assert!(!conn.is_broken());
    let rows: Vec<(i32,)> = conn.query_collect("SELECT 1").await?;
    assert_eq!(rows, [(1,)]);

    assert_nul_rejected(conn.exec_drop("SELECT $1::int\0", (1_i32,)).await, "query");
    assert!(!conn.is_broken());
    let rows: Vec<(i32,)> = conn.exec_collect("SELECT $1::int", (2_i32,)).await?;
    assert_eq!(rows, [(2,)]);

    assert_nul_rejected(conn.prepare("SELECT $1::int\0").await, "query");
    assert!(!conn.is_broken());
    let stmt = conn.prepare("SELECT $1::int").await?;
    let rows: Vec<(i32,)> = conn.exec_collect(&stmt, (3_i32,)).await?;
    assert_eq!(rows, [(3,)]);
    conn.query_drop("SELECT 1").await?;
    Ok(())
}

#[compio::test]
async fn decode_errors_leave_connection_usable() -> Result<(), Error> {
    let mut conn = get_conn().await?;

    let result = conn
        .exec_collect::<(i32,), _, _>("SELECT 'x'::text FROM generate_series(1, 1000)", ())
        .await;
    assert!(matches!(&result, Err(Error::Decode(_))), "{result:?}");
    assert!(!conn.is_broken());
    let rows: Vec<(i32,)> = conn.exec_collect("SELECT $1::int", (7_i32,)).await?;
    assert_eq!(rows, [(7,)]);

    let stmt = conn
        .prepare("SELECT 'x'::text FROM generate_series(1, 1000)")
        .await?;
    let result = conn.exec_collect::<(i32,), _, _>(&stmt, ()).await;
    assert!(matches!(&result, Err(Error::Decode(_))), "{result:?}");
    assert!(!conn.is_broken());
    let rows: Vec<(i32,)> = conn.exec_collect("SELECT $1::int", (8_i32,)).await?;
    assert_eq!(rows, [(8,)]);

    let result = conn
        .query_collect::<(i32,)>("SELECT 'x'::text FROM generate_series(1, 1000); SELECT 2")
        .await;
    assert!(matches!(&result, Err(Error::Decode(_))), "{result:?}");
    assert!(!conn.is_broken());
    let rows: Vec<(i32,)> = conn.query_collect("SELECT 3").await?;
    assert_eq!(rows, [(3,)]);

    conn.query_drop("BEGIN").await?;
    let result = conn
        .exec_collect::<(i32,), _, _>("SELECT 'x'::text FROM generate_series(1, 1000)", ())
        .await;
    assert!(matches!(&result, Err(Error::Decode(_))), "{result:?}");
    assert!(conn.in_transaction());
    assert!(!conn.is_broken());
    let rows: Vec<(i32,)> = conn.exec_collect("SELECT $1::int", (9_i32,)).await?;
    assert_eq!(rows, [(9,)]);
    conn.query_drop("ROLLBACK").await?;
    assert!(!conn.in_transaction());
    let rows: Vec<(i32,)> = conn.query_collect("SELECT 10").await?;
    assert_eq!(rows, [(10,)]);
    Ok(())
}

#[compio::test]
async fn portal_decode_errors_leave_connection_usable() -> Result<(), Error> {
    let mut conn = get_conn().await?;

    for (max_rows, expected) in [(10_u32, 11_i32), (0, 12)] {
        let result = conn
            .exec_portal(
                "SELECT 'x'::text FROM generate_series(1, 100)",
                (),
                async |portal| {
                    portal
                        .exec_foreach(max_rows, |_: (i32,)| Ok::<_, Error>(()))
                        .await
                },
            )
            .await;
        assert!(matches!(&result, Err(Error::Decode(_))), "{result:?}");
        assert!(!conn.is_broken());
        let rows: Vec<(i32,)> = conn.exec_collect("SELECT $1::int", (expected,)).await?;
        assert_eq!(rows, [(expected,)]);
    }
    Ok(())
}

#[compio::test]
async fn prepare_batch_server_error_leaves_connection_usable() -> Result<(), Error> {
    let mut conn = get_conn().await?;

    let result = conn
        .prepare_batch(&["SELECT 1", "SELECT FROM WHERE", "SELECT 2"])
        .await;
    assert!(
        matches!(&result, Err(Error::Server(error)) if error.sqlstate_code() == "42601"),
        "{result:?}"
    );
    assert!(!conn.is_broken());
    let statements = conn
        .prepare_batch(&["SELECT $1::int", "SELECT $1::int + 1"])
        .await?;
    let rows: Vec<(i32,)> = conn.exec_collect(&statements[1], (13,)).await?;
    assert_eq!(rows, [(14,)]);
    Ok(())
}

#[derive(Debug, thiserror::Error)]
enum UserError {
    #[error("stopped at row {0}")]
    Stop(i32),
    #[error(transparent)]
    Library(#[from] Error),
}

fn closure_stopped_at<T>(result: &std::result::Result<T, UserError>, row: i32) -> bool {
    matches!(result, Err(UserError::Stop(stopped_at)) if *stopped_at == row)
}

fn closure_returned_protocol_bug<T>(result: &std::result::Result<T, Error>) -> bool {
    matches!(result, Err(Error::ProtocolBug(message)) if message == "from closure")
}

struct ProtocolBugHandler;

impl ExtendedHandler for ProtocolBugHandler {
    type Error = Error;

    fn row(
        &mut self,
        _cols: RowDescription<'_>,
        _row: DataRow<'_>,
        _context: &ConnContext,
    ) -> std::result::Result<(), Error> {
        Err(Error::ProtocolBug("from handler".into()))
    }
}

async fn assert_connection_usable(conn: &mut Conn) -> Result<(), Error> {
    assert!(!conn.is_broken());
    let rows: Vec<(i32,)> = conn.query_collect("SELECT 7").await?;
    assert_eq!(rows, [(7,)]);
    let rows: Vec<(i32,)> = conn.exec_collect("SELECT $1::int", (8_i32,)).await?;
    assert_eq!(rows, [(8,)]);
    Ok(())
}

#[compio::test]
async fn query_foreach_user_error_keeps_connection_usable() -> Result<(), Error> {
    let mut conn = get_conn().await?;
    let mut calls = 0;
    let result = conn
        .query_foreach("SELECT generate_series(1, 3)", |row: (i32,)| {
            calls += 1;
            Err(UserError::Stop(row.0))
        })
        .await;
    assert!(closure_stopped_at(&result, 1), "{result:?}");
    assert_eq!(calls, 1);
    assert_connection_usable(&mut conn).await
}

#[compio::test]
async fn exec_foreach_user_error_keeps_connection_usable() -> Result<(), Error> {
    let mut conn = get_conn().await?;
    let mut calls = 0;
    let result = conn
        .exec_foreach("SELECT generate_series(1, $1)", (3_i32,), |row: (i32,)| {
            calls += 1;
            Err(UserError::Stop(row.0))
        })
        .await;
    assert!(closure_stopped_at(&result, 1), "{result:?}");
    assert_eq!(calls, 1);
    assert_connection_usable(&mut conn).await
}

#[compio::test]
async fn query_foreach_closure_protocol_bug_keeps_connection_usable() -> Result<(), Error> {
    let mut conn = get_conn().await?;
    let mut calls = 0;
    let result = conn
        .query_foreach("SELECT generate_series(1, 3)", |_row: (i32,)| {
            calls += 1;
            Err(Error::ProtocolBug("from closure".into()))
        })
        .await;
    assert!(closure_returned_protocol_bug(&result), "{result:?}");
    assert_eq!(calls, 1);
    assert_connection_usable(&mut conn).await
}

#[compio::test]
async fn exec_foreach_closure_protocol_bug_keeps_connection_usable() -> Result<(), Error> {
    let mut conn = get_conn().await?;
    let mut calls = 0;
    let result = conn
        .exec_foreach("SELECT generate_series(1, $1)", (3_i32,), |_row: (i32,)| {
            calls += 1;
            Err(Error::ProtocolBug("from closure".into()))
        })
        .await;
    assert!(closure_returned_protocol_bug(&result), "{result:?}");
    assert_eq!(calls, 1);
    assert_connection_usable(&mut conn).await
}

#[compio::test]
async fn handler_error_does_not_hide_fatal_server_error() -> Result<(), Error> {
    let mut conn = get_conn().await?;
    let result = conn
        .query_foreach(
            "SELECT 1 UNION ALL SELECT pg_terminate_backend(pg_backend_pid())::int",
            |row: (i32,)| Err(UserError::Stop(row.0)),
        )
        .await;
    assert!(
        matches!(&result, Err(UserError::Library(Error::Server(server))) if server.sqlstate_code() == "57P01"),
        "{result:?}"
    );
    assert!(conn.is_broken());
    Ok(())
}

#[cfg(feature = "lowlevel")]
#[compio::test]
async fn pipeline_read_handler_error_keeps_connection_usable() -> Result<(), Error> {
    let mut conn = get_conn().await?;
    let stmt = conn.prepare("SELECT generate_series(1, $1)").await?;

    let (user_error, protocol_bug, rest) = conn
        .pipeline(async |p| {
            p.exec("SELECT generate_series(1, 3)", ())?;
            p.exec(&stmt, (3_i32,))?;
            p.exec(&stmt, (2_i32,))?;
            p.sync();

            let mut calls = 0;
            let mut handler = ForEachHandler::new(|row: (i32,)| {
                calls += 1;
                Err(UserError::Stop(row.0))
            });
            let user_error = p.read(&mut handler).await;
            assert_eq!(calls, 1);

            let protocol_bug = p.read(&mut ProtocolBugHandler).await;
            assert!(!p.is_aborted());

            let rest: Vec<(i32,)> = p.read_collect().await?;
            Ok::<_, Error>((user_error, protocol_bug, rest))
        })
        .await?;

    assert!(closure_stopped_at(&user_error, 1), "{user_error:?}");
    assert!(
        matches!(&protocol_bug, Err(Error::ProtocolBug(message)) if message == "from handler"),
        "{protocol_bug:?}"
    );
    assert_eq!(rest, [(1,), (2,)]);
    assert_connection_usable(&mut conn).await
}

#[compio::test]
async fn unnamed_portal_handler_error_keeps_connection_usable() -> Result<(), Error> {
    let mut conn = get_conn().await?;

    let (user_error, protocol_bug) = conn
        .exec_portal("SELECT generate_series(1, 5)", (), async |portal| {
            let mut calls = 0;
            let user_error = portal
                .exec_foreach(2, |row: (i32,)| {
                    calls += 1;
                    Err(UserError::Stop(row.0))
                })
                .await;
            assert_eq!(calls, 1);
            let protocol_bug = portal.exec(2, &mut ProtocolBugHandler).await;
            let mut handler = CollectHandler::<(i32,)>::new();
            let has_more = portal.exec(0, &mut handler).await?;
            assert!(!has_more);
            assert_eq!(handler.into_rows(), [(5,)]);
            Ok::<_, Error>((user_error, protocol_bug))
        })
        .await?;

    assert!(closure_stopped_at(&user_error, 1), "{user_error:?}");
    assert!(
        matches!(&protocol_bug, Err(Error::ProtocolBug(message)) if message == "from handler"),
        "{protocol_bug:?}"
    );
    assert_connection_usable(&mut conn).await
}

#[compio::test]
async fn named_portal_handler_error_keeps_connection_usable() -> Result<(), Error> {
    let mut conn = get_conn().await?;

    conn.transaction(async |conn, tx| {
        let mut portal = tx
            .exec_portal_named(conn, "SELECT generate_series(1, 5)", ())
            .await?;
        let mut calls = 0;
        let user_error = portal
            .exec_foreach(conn, 2, |row: (i32,)| {
                calls += 1;
                Err(UserError::Stop(row.0))
            })
            .await;
        assert!(closure_stopped_at(&user_error, 1), "{user_error:?}");
        assert_eq!(calls, 1);
        assert!(!portal.is_complete());

        let protocol_bug = portal
            .exec_foreach(conn, 2, |_row: (i32,)| {
                Err::<(), _>(Error::ProtocolBug("from closure".into()))
            })
            .await;
        assert!(
            closure_returned_protocol_bug(&protocol_bug),
            "{protocol_bug:?}"
        );
        assert!(!portal.is_complete());

        let rows: Vec<(i32,)> = portal.exec_collect(conn, 0).await?;
        assert_eq!(rows, [(5,)]);
        assert!(portal.is_complete());
        portal.close(conn).await
    })
    .await?;

    assert_connection_usable(&mut conn).await
}

#[compio::test]
async fn pipeline_deferred_constraint_error_at_sync_keeps_connection_usable() -> Result<(), Error> {
    let mut conn = get_conn().await?;
    conn.query_drop("CREATE TEMP TABLE compio_deferred_parent (id int PRIMARY KEY)")
        .await?;
    conn.query_drop(
        "CREATE TEMP TABLE compio_deferred_child (pid int REFERENCES compio_deferred_parent (id) DEFERRABLE INITIALLY DEFERRED)",
    )
    .await?;
    let stmt = conn.prepare("SELECT $1::int4").await?;

    let (insert, rows) = conn
        .pipeline(async |p| {
            p.exec("INSERT INTO compio_deferred_child VALUES (1)", ())?;
            p.sync();
            p.exec(&stmt, (5_i32,))?;
            p.sync();
            let insert = p.read_drop().await;
            let rows = p.read_collect::<(i32,)>().await;
            Ok::<_, Error>((insert, rows))
        })
        .await?;

    assert!(
        matches!(&insert, Err(Error::Server(server)) if server.sqlstate_code() == "23503"),
        "{insert:?}"
    );
    assert!(matches!(&rows, Ok(rows) if *rows == [(5,)]), "{rows:?}");
    assert!(!conn.is_broken());
    let rows: Vec<(i32,)> = conn.query_collect("SELECT 7").await?;
    assert_eq!(rows, [(7,)]);
    let rows: Vec<(i32,)> = conn.query_collect("SELECT 8").await?;
    assert_eq!(rows, [(8,)]);
    Ok(())
}

#[compio::test]
async fn named_portal_exec_error_returned_from_transaction_keeps_connection_usable()
-> Result<(), Error> {
    let mut conn = get_conn().await?;

    let result = conn
        .transaction(async |conn, tx| {
            let mut portal = tx
                .exec_portal_named(conn, "SELECT 10 / (3 - g) FROM generate_series(1, 5) g", ())
                .await?;
            let rows = portal.exec_collect::<(i32,)>(conn, 2).await?;
            assert_eq!(rows, [(5,), (10,)]);
            portal.exec_collect::<(i32,)>(conn, 2).await?;
            Ok::<_, Error>(())
        })
        .await;

    assert!(
        matches!(&result, Err(Error::Server(server)) if server.sqlstate_code() == "22012"),
        "{result:?}"
    );
    assert!(!conn.in_transaction());
    assert_connection_usable(&mut conn).await
}

#[compio::test]
async fn named_portal_exec_error_then_rollback_keeps_connection_usable() -> Result<(), Error> {
    let mut conn = get_conn().await?;

    let result = conn
        .transaction(async |conn, tx| {
            let mut portal = tx
                .exec_portal_named(conn, "SELECT 10 / (3 - g) FROM generate_series(1, 5) g", ())
                .await?;
            let rows = portal.exec_collect::<(i32,)>(conn, 2).await?;
            assert_eq!(rows, [(5,), (10,)]);
            let result = portal.exec_collect::<(i32,)>(conn, 2).await;
            assert!(
                matches!(&result, Err(Error::Server(server)) if server.sqlstate_code() == "22012"),
                "{result:?}"
            );
            assert!(conn.in_transaction());
            let result = portal.exec_collect::<(i32,)>(conn, 2).await;
            assert!(
                matches!(&result, Err(Error::Server(server)) if server.sqlstate_code() == "25P02"),
                "{result:?}"
            );
            Err::<(), _>(Error::InvalidUsage("stopped".into()))
        })
        .await;
    assert!(
        matches!(&result, Err(Error::InvalidUsage(message)) if message == "stopped"),
        "{result:?}"
    );

    assert!(!conn.in_transaction());
    assert_connection_usable(&mut conn).await
}

#[compio::test]
async fn named_portal_creation_error_keeps_connection_usable() -> Result<(), Error> {
    let mut conn = get_conn().await?;

    let result = conn
        .transaction(async |conn, tx| {
            let portal = tx
                .exec_portal_named(conn, "SELECT * FROM table_that_does_not_exist", ())
                .await;
            assert!(
                matches!(&portal, Err(Error::Server(server)) if server.sqlstate_code() == "42P01"),
                "{:?}",
                portal.as_ref().err()
            );
            portal?;
            Ok::<_, Error>(())
        })
        .await;

    assert!(
        matches!(&result, Err(Error::Server(server)) if server.sqlstate_code() == "42P01"),
        "{result:?}"
    );
    assert!(!conn.in_transaction());
    assert_connection_usable(&mut conn).await
}

#[compio::test]
async fn unnamed_portal_exec_after_error_keeps_connection_usable() -> Result<(), Error> {
    let mut conn = get_conn().await?;

    conn.exec_portal(
        "SELECT 10 / (3 - g) FROM generate_series(1, 5) g",
        (),
        async |portal| {
            let mut handler = CollectHandler::<(i32,)>::new();
            let result = portal.exec(2, &mut handler).await;
            assert!(matches!(&result, Ok(true)), "{result:?}");
            let result = portal.exec(2, &mut handler).await;
            assert!(
                matches!(&result, Err(Error::Server(server)) if server.sqlstate_code() == "22012"),
                "{result:?}"
            );
            let result = portal.exec(2, &mut handler).await;
            assert!(
                matches!(&result, Err(Error::Server(server)) if server.sqlstate_code() == "34000"),
                "{result:?}"
            );
            Ok::<_, Error>(())
        },
    )
    .await?;

    assert_connection_usable(&mut conn).await
}

#[compio::test]
async fn pipeline_encode_error_keeps_connection_usable() -> Result<(), Error> {
    let mut conn = get_conn().await?;
    let stmt = conn.prepare("SELECT $1::int4").await?;

    let (encode, rows) = conn
        .pipeline(async |p| {
            let encode = p.exec(&stmt, (i64::MAX,)).map(|_| ());
            p.exec(&stmt, (2_i32,))?;
            p.sync();
            let rows = p.read_collect::<(i32,)>().await?;
            Ok::<_, Error>((encode, rows))
        })
        .await?;

    assert!(
        matches!(&encode, Err(error @ Error::Encode(_)) if !error.is_connection_broken()),
        "{encode:?}"
    );
    assert_eq!(rows, [(2,)]);
    assert_connection_usable(&mut conn).await
}
