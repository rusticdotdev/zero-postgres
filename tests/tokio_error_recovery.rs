#![allow(clippy::panic_in_result_fn, clippy::shadow_unrelated)]

use zero_postgres::Error;
use zero_postgres::handler::CollectHandler;
use zero_postgres::tokio::Conn;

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

#[tokio::test]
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

#[tokio::test]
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

#[tokio::test]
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

#[tokio::test]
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

#[tokio::test]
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

async fn assert_connection_usable(conn: &mut Conn) -> Result<(), Error> {
    assert!(!conn.is_broken());
    let rows: Vec<(i32,)> = conn.query_collect("SELECT 7").await?;
    assert_eq!(rows, [(7,)]);
    let rows: Vec<(i32,)> = conn.exec_collect("SELECT $1::int", (8_i32,)).await?;
    assert_eq!(rows, [(8,)]);
    Ok(())
}

#[tokio::test]
async fn pipeline_deferred_constraint_error_at_sync_keeps_connection_usable() -> Result<(), Error> {
    let mut conn = get_conn().await?;
    conn.query_drop("CREATE TEMP TABLE tokio_deferred_parent (id int PRIMARY KEY)")
        .await?;
    conn.query_drop(
        "CREATE TEMP TABLE tokio_deferred_child (pid int REFERENCES tokio_deferred_parent (id) DEFERRABLE INITIALLY DEFERRED)",
    )
    .await?;
    let stmt = conn.prepare("SELECT $1::int4").await?;

    let (insert, rows) = conn
        .pipeline(async |p| {
            p.exec("INSERT INTO tokio_deferred_child VALUES (1)", ())?;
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

#[tokio::test]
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

#[tokio::test]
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

#[tokio::test]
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

#[tokio::test]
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

#[tokio::test]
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
