//! Test that a connection remains usable after an extended-query server error.
//!
//! Verifies the state machine drains to ReadyForQuery internally,
//! so the next query sees a clean protocol state.

#![allow(clippy::panic_in_result_fn, clippy::shadow_unrelated)]

use zero_postgres::ConnContext;
use zero_postgres::Error;
use zero_postgres::conversion::FromRow;
use zero_postgres::handler::{CollectHandler, DropHandler, ExtendedHandler};
use zero_postgres::protocol::backend::query::{CommandComplete, DataRow, RowDescription};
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
fn pipeline_returns_deferred_constraint_error_raised_during_cleanup() -> Result<(), Error> {
    let mut conn = get_conn()?;
    conn.query_drop(
        "CREATE TEMP TABLE cleanup_rows (id int4 UNIQUE DEFERRABLE INITIALLY DEFERRED)",
    )?;

    for sync_after_reads in [true, false] {
        let result = conn.pipeline(|p| {
            p.exec("INSERT INTO cleanup_rows VALUES (1)", ())?;
            p.exec("INSERT INTO cleanup_rows VALUES (1)", ())?;
            p.read_drop()?;
            p.read_drop()?;
            if sync_after_reads {
                p.sync();
            }
            Ok::<_, Error>(())
        });

        assert!(
            matches!(&result, Err(Error::Server(server)) if server.sqlstate_code() == "23505"),
            "{result:?}"
        );
        let rows: Vec<(i64,)> = conn.query_collect("SELECT count(*) FROM cleanup_rows")?;
        assert_eq!(rows, [(0,)]);
        assert_connection_usable(&mut conn)?;
    }
    Ok(())
}

#[test]
fn pipeline_returns_closure_error_over_cleanup_error() -> Result<(), Error> {
    let mut conn = get_conn()?;

    let result = conn.pipeline(|p| {
        p.exec("SELECT 1/0", ())?;
        Err::<(), _>(Error::InvalidUsage("from closure".into()))
    });

    assert!(
        matches!(&result, Err(Error::InvalidUsage(message)) if message == "from closure"),
        "{result:?}"
    );
    assert_connection_usable(&mut conn)
}

#[test]
fn pipeline_returns_broken_connection_error_over_closure_error() -> Result<(), Error> {
    let mut conn = get_conn()?;

    let result = conn.pipeline(|p| {
        p.exec("SELECT pg_terminate_backend(pg_backend_pid())", ())?;
        Err::<(), _>(Error::InvalidUsage("from closure".into()))
    });

    assert!(
        matches!(&result, Err(Error::Server(server)) if server.sqlstate_code() == "57P01"),
        "{result:?}"
    );
    assert!(conn.is_broken());
    Ok(())
}

#[test]
fn pipeline_returns_error_when_connection_breaks_before_commit() -> Result<(), Error> {
    const TERMINATE: &str = "SELECT pg_terminate_backend(pg_backend_pid())";

    let mut conn = get_conn()?;
    let result = conn.pipeline(|p| p.exec(TERMINATE, ()));
    assert!(
        matches!(&result, Err(Error::Server(server)) if server.sqlstate_code() == "57P01"),
        "{result:?}"
    );
    assert!(conn.is_broken());

    let result = conn.pipeline(|p| p.exec("SELECT 1", ()));
    assert!(matches!(result, Err(Error::ConnectionBroken)), "{result:?}");

    let result = conn.pipeline(|_p| Ok::<_, Error>(()));
    assert!(matches!(result, Err(Error::ConnectionBroken)), "{result:?}");

    let mut conn = get_conn()?;
    let result = conn.pipeline(|p| {
        p.exec(TERMINATE, ())?;
        p.read_drop().unwrap_err();
        Ok::<_, Error>(())
    });
    assert!(matches!(result, Err(Error::ConnectionBroken)), "{result:?}");
    Ok(())
}

#[test]
fn exec_portal_returns_broken_connection_error_over_closure_error() -> Result<(), Error> {
    let mut conn = get_conn()?;
    let mut terminator = get_conn()?;
    let pid: Option<(i32,)> = conn.query_first("SELECT pg_backend_pid()")?;

    let result = conn.exec_portal("SELECT 1", (), |_portal| {
        terminator.exec_drop("SELECT pg_terminate_backend($1, 5000)", pid.unwrap())?;
        Err::<(), _>(Error::InvalidUsage("from closure".into()))
    });

    let error = result.unwrap_err();
    assert!(error.is_connection_broken(), "{error:?}");
    assert!(conn.is_broken());
    Ok(())
}

#[test]
fn exec_portal_returns_closure_error_that_broke_connection() -> Result<(), Error> {
    let mut conn = get_conn()?;

    let result = conn.exec_portal(
        "SELECT pg_terminate_backend(pg_backend_pid())",
        (),
        |portal| portal.exec(0, &mut DropHandler::new()),
    );

    assert!(
        matches!(&result, Err(Error::Server(server)) if server.sqlstate_code() == "57P01"),
        "{result:?}"
    );
    assert!(conn.is_broken());
    Ok(())
}

#[test]
fn exec_portal_returns_closure_error_over_sync_error() -> Result<(), Error> {
    let mut conn = get_conn()?;
    conn.query_drop(
        "CREATE TEMP TABLE portal_rows (id int4 UNIQUE DEFERRABLE INITIALLY DEFERRED)",
    )?;

    let result = conn.exec_portal("INSERT INTO portal_rows VALUES (1), (1)", (), |portal| {
        portal.exec(0, &mut DropHandler::new())?;
        Err::<(), _>(Error::InvalidUsage("from closure".into()))
    });

    assert!(
        matches!(&result, Err(Error::InvalidUsage(message)) if message == "from closure"),
        "{result:?}"
    );
    assert_connection_usable(&mut conn)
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

#[test]
fn exec_batch_server_error_stores_no_rows() -> Result<(), Error> {
    let mut conn = get_conn()?;
    conn.query_drop("CREATE TEMP TABLE batch_rows (id int4 PRIMARY KEY)")?;
    let stmt = conn.prepare("INSERT INTO batch_rows VALUES ($1)")?;

    for duplicate_index in [1, 5_000, 10_000] {
        let mut rows: Vec<(i32,)> = (0..=10_000).map(|id| (id,)).collect();
        rows[duplicate_index] = (0,);
        let duplicate = conn.exec_batch_drop(&stmt, &rows);
        assert!(
            matches!(&duplicate, Err(Error::Server(server)) if server.sqlstate_code() == "23505"),
            "{duplicate:?}"
        );
        let stored: Vec<(i64,)> = conn.query_collect("SELECT count(*) FROM batch_rows")?;
        assert_eq!(stored, [(0,)]);
        assert_connection_usable(&mut conn)?;
    }
    Ok(())
}

#[test]
fn exec_batch_encode_error_before_sending_keeps_connection_usable() -> Result<(), Error> {
    let mut conn = get_conn()?;
    conn.query_drop("CREATE TEMP TABLE batch_rows (id int4 PRIMARY KEY)")?;
    let stmt = conn.prepare("INSERT INTO batch_rows VALUES ($1)")?;

    let result = conn.exec_batch_drop(&stmt, &[(1_i64,), (2,), (i64::MAX,)]);
    assert!(matches!(&result, Err(Error::Encode(_))), "{result:?}");
    let stored: Vec<(i64,)> = conn.query_collect("SELECT count(*) FROM batch_rows")?;
    assert_eq!(stored, [(0,)]);
    assert_connection_usable(&mut conn)
}

#[test]
fn exec_batch_encode_error_after_sending_stores_no_rows() -> Result<(), Error> {
    let mut conn = get_conn()?;
    conn.query_drop("CREATE TEMP TABLE batch_rows (id int4 PRIMARY KEY)")?;
    let stmt = conn.prepare("INSERT INTO batch_rows VALUES ($1) RETURNING id")?;
    let mut rows: Vec<(i64,)> = (0..10_000).map(|id| (id,)).collect();
    rows.push((i64::MAX,));

    let dropped = conn.exec_batch_drop(&stmt, &rows);
    assert!(matches!(&dropped, Err(Error::Encode(_))), "{dropped:?}");
    assert_connection_usable(&mut conn)?;
    let mut handler = CollectHandler::<(i32,)>::new();
    let handled = conn.exec_batch(&stmt, &rows, &mut handler);
    assert!(matches!(&handled, Err(Error::Encode(_))), "{handled:?}");
    assert_connection_usable(&mut conn)?;

    let stored: Vec<(i64,)> = conn.query_collect("SELECT count(*) FROM batch_rows")?;
    assert_eq!(stored, [(0,)]);
    Ok(())
}

struct BatchResultCounter {
    result_starts: usize,
    ids: Vec<i32>,
    affected_rows: Vec<Option<u64>>,
}

impl ExtendedHandler for BatchResultCounter {
    type Error = Error;

    fn result_start(&mut self, _cols: RowDescription<'_>) -> Result<(), Error> {
        self.result_starts += 1;
        Ok(())
    }

    fn row(
        &mut self,
        cols: RowDescription<'_>,
        row: DataRow<'_>,
        context: &ConnContext,
    ) -> Result<(), Error> {
        let (id,) = <(i32,)>::from_row_binary(cols.fields(), row, context)?;
        self.ids.push(id);
        Ok(())
    }

    fn result_end(&mut self, complete: CommandComplete<'_>) -> Result<(), Error> {
        self.affected_rows.push(complete.rows_affected());
        Ok(())
    }
}

#[test]
fn exec_batch_calls_handler_for_each_parameter_set() -> Result<(), Error> {
    let mut conn = get_conn()?;
    conn.query_drop("CREATE TEMP TABLE batch_rows (id int4)")?;
    let returning = "INSERT INTO batch_rows VALUES ($1), ($1 + 1) RETURNING id";
    let stmt = conn.prepare(returning)?;
    let rows: Vec<(i32,)> = (0..10_000).map(|index| (index * 2,)).collect();
    let ids: Vec<i32> = (0..20_000).collect();

    let mut from_statement = BatchResultCounter {
        result_starts: 0,
        ids: Vec::new(),
        affected_rows: Vec::new(),
    };
    conn.exec_batch(&stmt, &rows, &mut from_statement)??;
    assert_eq!(from_statement.result_starts, rows.len());
    assert_eq!(from_statement.ids, ids);
    assert_eq!(from_statement.affected_rows, vec![Some(2); rows.len()]);

    let mut from_sql = CollectHandler::<(i32,)>::new();
    conn.exec_batch(returning, &rows, &mut from_sql)??;
    let sql_ids: Vec<i32> = from_sql.into_rows().into_iter().map(|(id,)| id).collect();
    assert_eq!(sql_ids, ids);

    let mut without_rows = BatchResultCounter {
        result_starts: 0,
        ids: Vec::new(),
        affected_rows: Vec::new(),
    };
    conn.exec_batch(
        "DELETE FROM batch_rows WHERE id = $1",
        &[(0,), (-1,), (1,)],
        &mut without_rows,
    )??;
    assert_eq!(without_rows.result_starts, 0);
    assert_eq!(without_rows.affected_rows, [Some(2), Some(0), Some(2)]);
    assert_connection_usable(&mut conn)
}

struct FailingHandler {
    results_before_failure: usize,
    calls_after_failure: usize,
}

impl ExtendedHandler for FailingHandler {
    type Error = Error;

    fn row(
        &mut self,
        _cols: RowDescription<'_>,
        _row: DataRow<'_>,
        _context: &ConnContext,
    ) -> Result<(), Error> {
        Ok(())
    }

    fn result_end(&mut self, _complete: CommandComplete<'_>) -> Result<(), Error> {
        match self.results_before_failure.checked_sub(1) {
            Some(remaining) => {
                self.results_before_failure = remaining;
                Ok(())
            }
            None => {
                self.calls_after_failure += 1;
                Err(Error::InvalidUsage("handler".into()))
            }
        }
    }
}

#[test]
fn exec_batch_handler_error_stores_all_rows() -> Result<(), Error> {
    let mut conn = get_conn()?;
    conn.query_drop("CREATE TEMP TABLE batch_rows (id int4)")?;
    let insert = "INSERT INTO batch_rows VALUES ($1) RETURNING id";
    let stmt = conn.prepare(insert)?;

    for (row_count, failing_index) in [
        (1, 0),
        (3, 2),
        (10_000, 0),
        (10_000, 5_000),
        (10_000, 9_999),
    ] {
        let rows: Vec<(i32,)> = (0..row_count).map(|id| (id,)).collect();
        for use_prepared in [true, false] {
            let mut handler = FailingHandler {
                results_before_failure: failing_index,
                calls_after_failure: 0,
            };
            let result = match use_prepared {
                true => conn.exec_batch(&stmt, &rows, &mut handler),
                false => conn.exec_batch(insert, &rows, &mut handler),
            };
            assert!(
                matches!(&result, Ok(Err(Error::InvalidUsage(message))) if message == "handler"),
                "{result:?}"
            );
            assert_eq!(handler.calls_after_failure, 1);
            let stored: Vec<(i64,)> = conn.query_collect("SELECT count(*) FROM batch_rows")?;
            assert_eq!(stored, [(rows.len() as i64,)]);
            conn.query_drop("TRUNCATE batch_rows")?;
            assert_connection_usable(&mut conn)?;
        }
    }
    Ok(())
}

#[test]
fn exec_batch_handler_error_in_transaction_rolls_back() -> Result<(), Error> {
    let mut conn = get_conn()?;
    conn.query_drop("CREATE TEMP TABLE batch_rows (id int4)")?;

    let result = conn.transaction(|conn, _tx| {
        conn.query_drop("INSERT INTO batch_rows VALUES (1)")?;
        let mut handler = FailingHandler {
            results_before_failure: 1,
            calls_after_failure: 0,
        };
        conn.exec_batch(
            "INSERT INTO batch_rows VALUES ($1)",
            &[(2,), (3,), (4,)],
            &mut handler,
        )?
    });
    assert!(
        matches!(&result, Err(Error::InvalidUsage(message)) if message == "handler"),
        "{result:?}"
    );
    let stored: Vec<(i64,)> = conn.query_collect("SELECT count(*) FROM batch_rows")?;
    assert_eq!(stored, [(0,)]);
    assert_connection_usable(&mut conn)
}

#[test]
fn exec_batch_deferred_constraint_error_stores_no_rows() -> Result<(), Error> {
    let mut conn = get_conn()?;
    conn.query_drop("CREATE TEMP TABLE batch_rows (id int4 UNIQUE DEFERRABLE INITIALLY DEFERRED)")?;

    let mut handler = DropHandler::new();
    let result = conn.exec_batch(
        "INSERT INTO batch_rows VALUES ($1)",
        &[(1,), (1,)],
        &mut handler,
    );
    assert!(
        matches!(&result, Err(Error::Server(server)) if server.sqlstate_code() == "23505"),
        "{result:?}"
    );
    let stored: Vec<(i64,)> = conn.query_collect("SELECT count(*) FROM batch_rows")?;
    assert_eq!(stored, [(0,)]);
    assert_connection_usable(&mut conn)
}

#[test]
fn exec_batch_returns_server_error_after_handler_error() -> Result<(), Error> {
    let mut conn = get_conn()?;
    conn.query_drop("CREATE TEMP TABLE batch_rows (id int4 PRIMARY KEY)")?;

    for row_count in [3, 10_000] {
        let mut rows: Vec<(i32,)> = (0..row_count).map(|id| (id,)).collect();
        rows.push((0,));
        let mut handler = FailingHandler {
            results_before_failure: 1,
            calls_after_failure: 0,
        };
        let result = conn.exec_batch("INSERT INTO batch_rows VALUES ($1)", &rows, &mut handler);
        assert!(
            matches!(&result, Err(Error::Server(server)) if server.sqlstate_code() == "23505"),
            "{result:?}"
        );
        assert_eq!(handler.calls_after_failure, 1);
        let stored: Vec<(i64,)> = conn.query_collect("SELECT count(*) FROM batch_rows")?;
        assert_eq!(stored, [(0,)]);
        assert_connection_usable(&mut conn)?;
    }
    Ok(())
}
