//! Test that a connection remains usable after an extended-query server error.
//!
//! Verifies the state machine drains to ReadyForQuery internally,
//! so the next query sees a clean protocol state.

#![allow(clippy::panic_in_result_fn, clippy::shadow_unrelated)]

use zero_postgres::Error;
use zero_postgres::state::extended::SyncStateMachine;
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
        assert_eq!(err.sqlstate(), Some(sqlstate), "{sql}: {err}");
        let rows: Vec<(i32,)> = conn.exec_collect("SELECT $1::int", (7_i32,))?;
        assert_eq!(rows, [(7,)]);
    }

    let err = conn
        .query_drop("SELECT * FROM missing_table")
        .expect_err("simple query should fail");
    assert_eq!(err.sqlstate(), Some("42P01"), "{err}");
    conn.query_drop("SELECT 1")?;

    let err = conn
        .exec_portal("SELECT $1::int4", ("abc",), |_portal| Ok(()))
        .expect_err("bind should fail");
    assert_eq!(err.sqlstate(), Some("22P02"), "{err}");
    assert!(!conn.is_broken());
    let rows: Vec<(i32,)> = conn.exec_collect("SELECT $1::int", (8_i32,))?;
    assert_eq!(rows, [(8,)]);

    let err = conn
        .lowlevel_bind("", "SELECT $1::int4", ("abc",))
        .expect_err("bind should fail");
    assert_eq!(err.sqlstate(), Some("22P02"), "{err}");
    assert!(!conn.is_broken());
    conn.drive(&mut SyncStateMachine::new())?;
    let rows: Vec<(i32,)> = conn.exec_collect("SELECT $1::int", (9_i32,))?;
    assert_eq!(rows, [(9,)]);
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

    assert_nul_rejected(
        conn.lowlevel_bind("por\0tal", &stmt, (4_i32,)),
        "portal name",
    );
    assert!(!conn.is_broken());
    let rows: Vec<(i32,)> = conn.exec_collect(&stmt, (5_i32,))?;
    assert_eq!(rows, [(5,)]);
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
            |portal| portal.exec_foreach(max_rows, |_: (i32,)| Ok(())),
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
        matches!(&result, Err(Error::Server(error)) if error.code() == "42601"),
        "{result:?}"
    );
    assert!(!conn.is_broken());
    let statements = conn.prepare_batch(&["SELECT $1::int", "SELECT $1::int + 1"])?;
    let rows: Vec<(i32,)> = conn.exec_collect(&statements[1], (13,))?;
    assert_eq!(rows, [(14,)]);
    Ok(())
}
