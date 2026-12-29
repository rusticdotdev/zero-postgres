//! Test that a connection remains usable after an extended-query server error.
//!
//! Verifies the state machine drains to ReadyForQuery internally,
//! so the next query sees a clean protocol state.

#![allow(clippy::panic_in_result_fn, clippy::shadow_unrelated)]

use zero_postgres::Error;
use zero_postgres::handler::CollectHandler;
use zero_postgres::sync::Conn;

fn get_conn() -> Result<Conn, Error> {
    let db_url = std::env::var("DATABASE_URL")
        .unwrap_or_else(|_| "postgres://localhost/postgres".to_string());
    Conn::new(db_url.as_str())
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

#[test]
fn server_errors_leave_connection_usable() -> Result<(), Error> {
    let mut conn = get_conn()?;

    for (sql, sqlstate) in REJECTED {
        let err = conn.exec_drop(sql, (0_i32,)).expect_err(sql);
        assert_eq!(err.sqlstate_code(), Some(sqlstate), "{sql}: {err}");
        let rows: Vec<(i32,)> = conn.exec_collect("SELECT $1::int", (7_i32,))?;
        assert_eq!(rows, [(7,)]);
    }

    let err = conn
        .query_drop("SELECT * FROM missing_table")
        .expect_err("simple query should fail");
    assert_eq!(err.sqlstate_code(), Some("42P01"), "{err}");
    conn.query_drop("SELECT 1")?;

    let err = conn
        .exec_portal("SELECT $1::int4", ("abc",), |_portal| Ok::<_, Error>(()))
        .expect_err("bind should fail");
    assert_eq!(err.sqlstate_code(), Some("22P02"), "{err}");
    assert!(!conn.is_broken());
    let rows: Vec<(i32,)> = conn.exec_collect("SELECT $1::int", (8_i32,))?;
    assert_eq!(rows, [(8,)]);
    Ok(())
}

#[test]
fn nul_byte_rejection_leaves_connection_usable() -> Result<(), Error> {
    let mut conn = get_conn()?;

    assert_nul_rejected(conn.query_drop("SELECT 1\0; SELECT 2"), "query");
    assert!(!conn.is_broken());
    let rows: Vec<(i32,)> = conn.query_collect("SELECT 1")?;
    assert_eq!(rows, [(1,)]);

    assert_nul_rejected(conn.exec_drop("SELECT $1::int\0", (1_i32,)), "query");
    assert!(!conn.is_broken());
    let rows: Vec<(i32,)> = conn.exec_collect("SELECT $1::int", (2_i32,))?;
    assert_eq!(rows, [(2,)]);

    assert_nul_rejected(conn.prepare("SELECT $1::int\0"), "query");
    assert!(!conn.is_broken());
    let stmt = conn.prepare("SELECT $1::int")?;
    let rows: Vec<(i32,)> = conn.exec_collect(&stmt, (3_i32,))?;
    assert_eq!(rows, [(3,)]);
    conn.query_drop("SELECT 1")?;
    Ok(())
}

#[test]
fn decode_errors_leave_connection_usable() -> Result<(), Error> {
    let mut conn = get_conn()?;

    let result =
        conn.exec_collect::<(i32,), _, _>("SELECT 'x'::text FROM generate_series(1, 1000)", ());
    assert!(matches!(&result, Err(Error::Decode(_))), "{result:?}");
    assert!(!conn.is_broken());
    let rows: Vec<(i32,)> = conn.exec_collect("SELECT $1::int", (7_i32,))?;
    assert_eq!(rows, [(7,)]);

    let stmt = conn.prepare("SELECT 'x'::text FROM generate_series(1, 1000)")?;
    let result = conn.exec_collect::<(i32,), _, _>(&stmt, ());
    assert!(matches!(&result, Err(Error::Decode(_))), "{result:?}");
    assert!(!conn.is_broken());
    let rows: Vec<(i32,)> = conn.exec_collect("SELECT $1::int", (8_i32,))?;
    assert_eq!(rows, [(8,)]);

    let result =
        conn.query_collect::<(i32,)>("SELECT 'x'::text FROM generate_series(1, 1000); SELECT 2");
    assert!(matches!(&result, Err(Error::Decode(_))), "{result:?}");
    assert!(!conn.is_broken());
    let rows: Vec<(i32,)> = conn.query_collect("SELECT 3")?;
    assert_eq!(rows, [(3,)]);

    conn.query_drop("BEGIN")?;
    let result =
        conn.exec_collect::<(i32,), _, _>("SELECT 'x'::text FROM generate_series(1, 1000)", ());
    assert!(matches!(&result, Err(Error::Decode(_))), "{result:?}");
    assert!(conn.in_transaction());
    assert!(!conn.is_broken());
    let rows: Vec<(i32,)> = conn.exec_collect("SELECT $1::int", (9_i32,))?;
    assert_eq!(rows, [(9,)]);
    conn.query_drop("ROLLBACK")?;
    assert!(!conn.in_transaction());
    let rows: Vec<(i32,)> = conn.query_collect("SELECT 10")?;
    assert_eq!(rows, [(10,)]);
    Ok(())
}

#[test]
fn portal_decode_errors_leave_connection_usable() -> Result<(), Error> {
    let mut conn = get_conn()?;

    for (max_rows, expected) in [(10_u32, 11_i32), (0, 12)] {
        let result = conn.exec_portal(
            "SELECT 'x'::text FROM generate_series(1, 100)",
            (),
            |portal| portal.exec_foreach(max_rows, |_: (i32,)| Ok::<_, Error>(())),
        );
        assert!(matches!(&result, Err(Error::Decode(_))), "{result:?}");
        assert!(!conn.is_broken());
        let rows: Vec<(i32,)> = conn.exec_collect("SELECT $1::int", (expected,))?;
        assert_eq!(rows, [(expected,)]);
    }
    Ok(())
}

#[test]
fn prepare_batch_server_error_leaves_connection_usable() -> Result<(), Error> {
    let mut conn = get_conn()?;

    let result = conn.prepare_batch(&["SELECT 1", "SELECT FROM WHERE", "SELECT 2"]);
    assert!(
        matches!(&result, Err(Error::Server(error)) if error.sqlstate_code() == "42601"),
        "{result:?}"
    );
    assert!(!conn.is_broken());
    let statements = conn.prepare_batch(&["SELECT $1::int", "SELECT $1::int + 1"])?;
    let rows: Vec<(i32,)> = conn.exec_collect(&statements[1], (13,))?;
    assert_eq!(rows, [(14,)]);
    Ok(())
}

fn assert_connection_usable(conn: &mut Conn) -> Result<(), Error> {
    assert!(!conn.is_broken());
    let rows: Vec<(i32,)> = conn.query_collect("SELECT 7")?;
    assert_eq!(rows, [(7,)]);
    let rows: Vec<(i32,)> = conn.exec_collect("SELECT $1::int", (8_i32,))?;
    assert_eq!(rows, [(8,)]);
    Ok(())
}

#[test]
fn pipeline_deferred_constraint_error_at_sync_keeps_connection_usable() -> Result<(), Error> {
    let mut conn = get_conn()?;
    conn.query_drop("CREATE TEMP TABLE sync_deferred_parent (id int PRIMARY KEY)")?;
    conn.query_drop(
        "CREATE TEMP TABLE sync_deferred_child (pid int REFERENCES sync_deferred_parent (id) DEFERRABLE INITIALLY DEFERRED)",
    )?;
    let stmt = conn.prepare("SELECT $1::int4")?;

    let (insert, rows) = conn.pipeline(|p| {
        p.exec("INSERT INTO sync_deferred_child VALUES (1)", ())?;
        p.sync();
        p.exec(&stmt, (5_i32,))?;
        p.sync();
        let insert = p.read_drop();
        let rows = p.read_collect::<(i32,)>();
        Ok::<_, Error>((insert, rows))
    })?;

    assert!(
        matches!(&insert, Err(Error::Server(server)) if server.sqlstate_code() == "23503"),
        "{insert:?}"
    );
    assert!(matches!(&rows, Ok(rows) if *rows == [(5,)]), "{rows:?}");
    assert!(!conn.is_broken());
    let rows: Vec<(i32,)> = conn.query_collect("SELECT 7")?;
    assert_eq!(rows, [(7,)]);
    let rows: Vec<(i32,)> = conn.query_collect("SELECT 8")?;
    assert_eq!(rows, [(8,)]);
    Ok(())
}

#[test]
fn named_portal_exec_error_returned_from_transaction_keeps_connection_usable() -> Result<(), Error>
{
    let mut conn = get_conn()?;

    let result = conn.transaction(|conn, tx| {
        let mut portal =
            tx.exec_portal_named(conn, "SELECT 10 / (3 - g) FROM generate_series(1, 5) g", ())?;
        let rows = portal.exec_collect::<(i32,)>(conn, 2)?;
        assert_eq!(rows, [(5,), (10,)]);
        portal.exec_collect::<(i32,)>(conn, 2)?;
        Ok::<_, Error>(())
    });

    assert!(
        matches!(&result, Err(Error::Server(server)) if server.sqlstate_code() == "22012"),
        "{result:?}"
    );
    assert!(!conn.in_transaction());
    assert_connection_usable(&mut conn)
}

#[test]
fn named_portal_exec_error_then_rollback_keeps_connection_usable() -> Result<(), Error> {
    let mut conn = get_conn()?;

    let result = conn.transaction(|conn, tx| {
        let mut portal =
            tx.exec_portal_named(conn, "SELECT 10 / (3 - g) FROM generate_series(1, 5) g", ())?;
        let rows = portal.exec_collect::<(i32,)>(conn, 2)?;
        assert_eq!(rows, [(5,), (10,)]);
        let result = portal.exec_collect::<(i32,)>(conn, 2);
        assert!(
            matches!(&result, Err(Error::Server(server)) if server.sqlstate_code() == "22012"),
            "{result:?}"
        );
        assert!(conn.in_transaction());
        let result = portal.exec_collect::<(i32,)>(conn, 2);
        assert!(
            matches!(&result, Err(Error::Server(server)) if server.sqlstate_code() == "25P02"),
            "{result:?}"
        );
        Err::<(), _>(Error::InvalidUsage("stopped".into()))
    });
    assert!(
        matches!(&result, Err(Error::InvalidUsage(message)) if message == "stopped"),
        "{result:?}"
    );

    assert!(!conn.in_transaction());
    assert_connection_usable(&mut conn)
}

#[test]
fn named_portal_creation_error_keeps_connection_usable() -> Result<(), Error> {
    let mut conn = get_conn()?;

    let result = conn.transaction(|conn, tx| {
        let portal = tx.exec_portal_named(conn, "SELECT * FROM table_that_does_not_exist", ());
        assert!(
            matches!(&portal, Err(Error::Server(server)) if server.sqlstate_code() == "42P01"),
            "{:?}",
            portal.as_ref().err()
        );
        portal?;
        Ok::<_, Error>(())
    });

    assert!(
        matches!(&result, Err(Error::Server(server)) if server.sqlstate_code() == "42P01"),
        "{result:?}"
    );
    assert!(!conn.in_transaction());
    assert_connection_usable(&mut conn)
}

#[test]
fn unnamed_portal_exec_after_error_keeps_connection_usable() -> Result<(), Error> {
    let mut conn = get_conn()?;

    conn.exec_portal(
        "SELECT 10 / (3 - g) FROM generate_series(1, 5) g",
        (),
        |portal| {
            let mut handler = CollectHandler::<(i32,)>::new();
            let result = portal.exec(2, &mut handler);
            assert!(matches!(&result, Ok(true)), "{result:?}");
            let result = portal.exec(2, &mut handler);
            assert!(
                matches!(&result, Err(Error::Server(server)) if server.sqlstate_code() == "22012"),
                "{result:?}"
            );
            let result = portal.exec(2, &mut handler);
            assert!(
                matches!(&result, Err(Error::Server(server)) if server.sqlstate_code() == "34000"),
                "{result:?}"
            );
            Ok::<_, Error>(())
        },
    )?;

    assert_connection_usable(&mut conn)
}

#[test]
fn pipeline_encode_error_keeps_connection_usable() -> Result<(), Error> {
    let mut conn = get_conn()?;
    let stmt = conn.prepare("SELECT $1::int4")?;

    let (encode, rows) = conn.pipeline(|p| {
        let encode = p.exec(&stmt, (i64::MAX,)).map(|_| ());
        p.exec(&stmt, (2_i32,))?;
        p.sync();
        let rows = p.read_collect::<(i32,)>()?;
        Ok::<_, Error>((encode, rows))
    })?;

    assert!(
        matches!(&encode, Err(error @ Error::Encode(_)) if !error.is_connection_broken()),
        "{encode:?}"
    );
    assert_eq!(rows, [(2,)]);
    assert_connection_usable(&mut conn)
}
