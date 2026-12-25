//! Tests for transaction behavior

#![allow(clippy::panic_in_result_fn, clippy::shadow_unrelated)]

use std::env;
use std::sync::atomic::{AtomicU32, Ordering};
use zero_postgres::Error;
use zero_postgres::handler::DropHandler;
use zero_postgres::sync::Conn;

static TABLE_COUNTER: AtomicU32 = AtomicU32::new(0);

fn get_conn() -> Result<Conn, Error> {
    let db_url =
        env::var("DATABASE_URL").unwrap_or_else(|_| "postgres://localhost/postgres".to_string());
    Conn::new(db_url.as_str())
}

struct TestTable {
    name: String,
}

impl TestTable {
    fn new(conn: &mut Conn) -> Result<Self, Error> {
        let id = TABLE_COUNTER.fetch_add(1, Ordering::SeqCst);
        let name = format!("tx_test_{}", id);
        conn.query_drop(&format!("DROP TABLE IF EXISTS {}", name))?;
        conn.query_drop(&format!(
            "CREATE TABLE {} (id SERIAL PRIMARY KEY, value INT)",
            name
        ))?;
        Ok(Self { name })
    }

    fn insert_sql(&self) -> String {
        format!("INSERT INTO {} (value) VALUES ($1)", self.name)
    }

    fn count(&self, conn: &mut Conn) -> Result<i64, Error> {
        let rows: Vec<(i64,)> =
            conn.query_collect(&format!("SELECT COUNT(*) FROM {}", self.name))?;
        Ok(rows[0].0)
    }

    fn cleanup(&self, conn: &mut Conn) {
        let _ = conn.query_drop(&format!("DROP TABLE IF EXISTS {}", self.name));
    }
}

#[test]
fn transaction_explicit_commit() -> Result<(), Error> {
    let mut conn = get_conn()?;
    let table = TestTable::new(&mut conn)?;
    let sql = table.insert_sql();

    conn.transaction(|conn, tx| {
        conn.exec_drop(sql.as_str(), (42,))?;
        tx.commit(conn)
    })?;

    assert_eq!(table.count(&mut conn)?, 1);
    table.cleanup(&mut conn);
    Ok(())
}

#[test]
fn transaction_explicit_rollback() -> Result<(), Error> {
    let mut conn = get_conn()?;
    let table = TestTable::new(&mut conn)?;
    let sql = table.insert_sql();

    conn.transaction(|conn, tx| {
        conn.exec_drop(sql.as_str(), (42,))?;
        tx.rollback(conn)
    })?;

    assert_eq!(table.count(&mut conn)?, 0);
    table.cleanup(&mut conn);
    Ok(())
}

#[test]
fn transaction_implicit_commit_on_ok() -> Result<(), Error> {
    let mut conn = get_conn()?;
    let table = TestTable::new(&mut conn)?;
    let sql = table.insert_sql();

    // Return Ok without explicit commit - should auto-commit
    conn.transaction(|conn, _tx| {
        conn.exec_drop(sql.as_str(), (42,))?;
        Ok::<_, Error>(())
    })?;

    // Data should be committed
    assert_eq!(table.count(&mut conn)?, 1);
    table.cleanup(&mut conn);
    Ok(())
}

#[test]
fn transaction_implicit_rollback_on_err() -> Result<(), Error> {
    let mut conn = get_conn()?;
    let table = TestTable::new(&mut conn)?;
    let sql = table.insert_sql();

    // Return Err without explicit rollback - should auto-rollback
    let result: Result<(), Error> = conn.transaction(|conn, _tx| {
        conn.exec_drop(sql.as_str(), (42,))?;
        Err(Error::InvalidUsage("intentional error".into()))
    });

    assert!(result.is_err());
    // Data should be rolled back
    assert_eq!(table.count(&mut conn)?, 0);
    table.cleanup(&mut conn);
    Ok(())
}

#[test]
fn transaction_implicit_commit_with_return_value() -> Result<(), Error> {
    let mut conn = get_conn()?;
    let table = TestTable::new(&mut conn)?;
    let sql = table.insert_sql();

    // Return Ok with a value without explicit commit
    let result: i32 = conn.transaction(|conn, _tx| {
        conn.exec_drop(sql.as_str(), (42,))?;
        Ok::<_, Error>(123)
    })?;

    assert_eq!(result, 123);
    assert_eq!(table.count(&mut conn)?, 1);
    table.cleanup(&mut conn);
    Ok(())
}

#[test]
fn transaction_implicit_commit_multiple_inserts() -> Result<(), Error> {
    let mut conn = get_conn()?;
    let table = TestTable::new(&mut conn)?;
    let sql = table.insert_sql();

    conn.transaction(|conn, _tx| {
        for i in 1..=5 {
            conn.exec_drop(sql.as_str(), (i,))?;
        }
        Ok::<_, Error>(())
    })?;

    assert_eq!(table.count(&mut conn)?, 5);
    table.cleanup(&mut conn);
    Ok(())
}

#[test]
fn transaction_implicit_rollback_partial_work() -> Result<(), Error> {
    let mut conn = get_conn()?;
    let table = TestTable::new(&mut conn)?;
    let sql = table.insert_sql();

    let result: Result<(), Error> = conn.transaction(|conn, _tx| {
        // Do some work
        conn.exec_drop(sql.as_str(), (1,))?;
        conn.exec_drop(sql.as_str(), (2,))?;
        // Then fail
        Err(Error::InvalidUsage("intentional error".into()))
    });

    assert!(result.is_err());
    // All work should be rolled back
    assert_eq!(table.count(&mut conn)?, 0);
    table.cleanup(&mut conn);
    Ok(())
}

#[test]
fn transaction_connection_usable_after_implicit_commit() -> Result<(), Error> {
    let mut conn = get_conn()?;
    let table = TestTable::new(&mut conn)?;
    let sql = table.insert_sql();

    // First transaction with implicit commit
    conn.transaction(|conn, _tx| {
        conn.exec_drop(sql.as_str(), (1,))?;
        Ok::<_, Error>(())
    })?;

    // Connection should be usable for another transaction
    conn.transaction(|conn, _tx| {
        conn.exec_drop(sql.as_str(), (2,))?;
        Ok::<_, Error>(())
    })?;

    assert_eq!(table.count(&mut conn)?, 2);
    table.cleanup(&mut conn);
    Ok(())
}

#[test]
fn transaction_connection_usable_after_implicit_rollback() -> Result<(), Error> {
    let mut conn = get_conn()?;
    let table = TestTable::new(&mut conn)?;
    let sql = table.insert_sql();

    // First transaction with implicit rollback
    let _: Result<(), Error> = conn.transaction(|conn, _tx| {
        conn.exec_drop(sql.as_str(), (1,))?;
        Err(Error::InvalidUsage("intentional error".into()))
    });

    // Connection should be usable for another transaction
    conn.transaction(|conn, _tx| {
        conn.exec_drop(sql.as_str(), (2,))?;
        Ok::<_, Error>(())
    })?;

    assert_eq!(table.count(&mut conn)?, 1);
    table.cleanup(&mut conn);
    Ok(())
}

#[test]
fn transaction_not_in_transaction_after_implicit_commit() -> Result<(), Error> {
    let mut conn = get_conn()?;

    conn.transaction(|conn, _tx| {
        assert!(conn.in_transaction());
        Ok::<_, Error>(())
    })?;

    assert!(!conn.in_transaction());
    Ok(())
}

#[test]
fn transaction_not_in_transaction_after_implicit_rollback() -> Result<(), Error> {
    let mut conn = get_conn()?;

    let _: Result<(), Error> =
        conn.transaction(|_conn, _tx| Err(Error::InvalidUsage("intentional error".into())));

    assert!(!conn.in_transaction());
    Ok(())
}

#[test]
#[expect(clippy::panic)]
fn transaction_closure_panic_marks_connection_broken() -> Result<(), Error> {
    let mut conn = get_conn()?;

    let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        conn.transaction::<_, (), Error>(|conn, _tx| {
            conn.query_drop("SELECT 1")?;
            panic!("intentional panic");
        })
    }));

    panicked.unwrap_err();
    assert!(conn.is_broken());
    let result = conn.query_drop("SELECT 1");
    assert!(matches!(result, Err(Error::ConnectionBroken)), "{result:?}");
    Ok(())
}

#[test]
fn transaction_closure_error_keeps_connection_usable() -> Result<(), Error> {
    let mut conn = get_conn()?;

    let result = conn.transaction(|conn, _tx| conn.query_drop("SELECT 1/0"));

    assert!(result.is_err(), "{result:?}");
    assert!(!conn.is_broken());
    assert!(!conn.in_transaction());
    let rows: Vec<(i32,)> = conn.query_collect("SELECT 1")?;
    assert_eq!(rows, vec![(1,)]);
    Ok(())
}

fn assert_transaction_ended_by_query<T: std::fmt::Debug>(conn: &Conn, result: &Result<T, Error>) {
    assert!(
        matches!(result, Err(Error::InvalidUsage(message)) if message.contains("requires Transaction::commit or Transaction::rollback")),
        "{result:?}"
    );
    assert!(conn.is_broken());
}

#[test]
fn transaction_ended_by_query_returns_error() -> Result<(), Error> {
    for sql in ["COMMIT", "ROLLBACK", "END"] {
        let mut conn = get_conn()?;
        let result = conn.transaction(|conn, _tx| conn.query_drop(sql));
        assert_transaction_ended_by_query(&conn, &result);

        let mut conn = get_conn()?;
        let result = conn.transaction(|conn, _tx| conn.exec_drop(sql, ()));
        assert_transaction_ended_by_query(&conn, &result);

        let mut conn = get_conn()?;
        let result = conn.transaction(|conn, tx| {
            let mut portal = tx.exec_portal_named(conn, sql, ())?;
            portal.exec(conn, 0, &mut DropHandler::new())
        });
        assert_transaction_ended_by_query(&conn, &result);

        let mut conn = get_conn()?;
        let result = conn.transaction(|conn, _tx| {
            conn.pipeline(|p| {
                p.exec(sql, ())?;
                p.sync();
                p.read_drop()
            })
        });
        assert_transaction_ended_by_query(&conn, &result);
    }
    Ok(())
}

#[test]
fn transaction_failed_then_rollback_by_query_returns_error() -> Result<(), Error> {
    let mut conn = get_conn()?;
    let result = conn.transaction(|conn, _tx| {
        conn.query_drop("SELECT 1/0").unwrap_err();
        conn.query_drop("ROLLBACK")
    });
    assert_transaction_ended_by_query(&conn, &result);
    Ok(())
}

#[test]
fn transaction_ignoring_commit_by_query_error_returns_error() -> Result<(), Error> {
    let mut conn = get_conn()?;
    let table = TestTable::new(&mut conn)?;
    let sql = table.insert_sql();

    let result = conn.transaction(|conn, _tx| {
        conn.exec_drop(sql.as_str(), (1,))?;
        let _ = conn.query_drop("COMMIT");
        let insert = conn.exec_drop(sql.as_str(), (2,));
        assert!(matches!(insert, Err(Error::ConnectionBroken)), "{insert:?}");
        Ok::<_, Error>(())
    });
    assert!(matches!(result, Err(Error::ConnectionBroken)), "{result:?}");

    let mut conn = get_conn()?;
    assert_eq!(table.count(&mut conn)?, 1);
    table.cleanup(&mut conn);
    Ok(())
}

#[test]
fn transaction_allows_savepoint_and_transaction_after_commit() -> Result<(), Error> {
    let mut conn = get_conn()?;

    conn.transaction(|conn, tx| {
        conn.query_drop("SAVEPOINT s")?;
        conn.query_drop("SELECT 1/0").unwrap_err();
        conn.query_drop("ROLLBACK TO s")?;
        conn.query_drop("RELEASE s")?;
        tx.commit(conn)?;
        conn.query_drop("SELECT 1")?;
        conn.query_drop("BEGIN")?;
        conn.query_drop("ROLLBACK")
    })?;

    conn.query_drop("BEGIN")?;
    conn.query_drop("COMMIT")?;
    assert!(!conn.is_broken());
    Ok(())
}
