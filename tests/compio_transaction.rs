//! Tests for async transaction behavior (compio)

#![cfg(feature = "compio")]
#![allow(clippy::panic_in_result_fn, clippy::shadow_unrelated)]

use std::env;
use std::panic::AssertUnwindSafe;
use std::sync::atomic::{AtomicU32, Ordering};
use std::task::Poll;
use std::time::Duration;
use zero_postgres::Error;
use zero_postgres::compio::Conn;
use zero_postgres::handler::DropHandler;

static TABLE_COUNTER: AtomicU32 = AtomicU32::new(0);

async fn get_conn() -> Result<Conn, Error> {
    let db_url =
        env::var("DATABASE_URL").unwrap_or_else(|_| "postgres://localhost/postgres".to_string());
    Conn::new(db_url.as_str()).await
}

struct TestTable {
    name: String,
}

impl TestTable {
    async fn new(conn: &mut Conn) -> Result<Self, Error> {
        let id = TABLE_COUNTER.fetch_add(1, Ordering::SeqCst);
        let name = format!("tx_test_compio_{}", id);
        conn.query_drop(&format!("DROP TABLE IF EXISTS {}", name))
            .await?;
        conn.query_drop(&format!(
            "CREATE TABLE {} (id SERIAL PRIMARY KEY, value INT)",
            name
        ))
        .await?;
        Ok(Self { name })
    }

    fn insert_sql(&self) -> String {
        format!("INSERT INTO {} (value) VALUES ($1)", self.name)
    }

    async fn count(&self, conn: &mut Conn) -> Result<i64, Error> {
        let rows: Vec<(i64,)> = conn
            .query_collect(&format!("SELECT COUNT(*) FROM {}", self.name))
            .await?;
        Ok(rows[0].0)
    }

    async fn cleanup(&self, conn: &mut Conn) {
        let _ = conn
            .query_drop(&format!("DROP TABLE IF EXISTS {}", self.name))
            .await;
    }
}

#[compio::test]
async fn transaction_explicit_commit() -> Result<(), Error> {
    let mut conn = get_conn().await?;
    let table = TestTable::new(&mut conn).await?;
    let sql = table.insert_sql();

    conn.transaction(async |conn, tx| {
        conn.exec_drop(sql.as_str(), (42,)).await?;
        tx.commit(conn).await
    })
    .await?;

    assert_eq!(table.count(&mut conn).await?, 1);
    table.cleanup(&mut conn).await;
    Ok(())
}

#[compio::test]
async fn transaction_explicit_rollback() -> Result<(), Error> {
    let mut conn = get_conn().await?;
    let table = TestTable::new(&mut conn).await?;
    let sql = table.insert_sql();

    conn.transaction(async |conn, tx| {
        conn.exec_drop(sql.as_str(), (42,)).await?;
        tx.rollback(conn).await
    })
    .await?;

    assert_eq!(table.count(&mut conn).await?, 0);
    table.cleanup(&mut conn).await;
    Ok(())
}

#[compio::test]
async fn transaction_implicit_commit_on_ok() -> Result<(), Error> {
    let mut conn = get_conn().await?;
    let table = TestTable::new(&mut conn).await?;
    let sql = table.insert_sql();

    // Return Ok without explicit commit - should auto-commit
    conn.transaction(async |conn, _tx| {
        conn.exec_drop(sql.as_str(), (42,)).await?;
        Ok::<_, Error>(())
    })
    .await?;

    // Data should be committed
    assert_eq!(table.count(&mut conn).await?, 1);
    table.cleanup(&mut conn).await;
    Ok(())
}

#[compio::test]
async fn transaction_implicit_rollback_on_err() -> Result<(), Error> {
    let mut conn = get_conn().await?;
    let table = TestTable::new(&mut conn).await?;
    let sql = table.insert_sql();

    // Return Err without explicit rollback - should auto-rollback
    let result: Result<(), Error> = conn
        .transaction(async |conn, _tx| {
            conn.exec_drop(sql.as_str(), (42,)).await?;
            Err(Error::InvalidUsage("intentional error".into()))
        })
        .await;

    assert!(result.is_err());
    // Data should be rolled back
    assert_eq!(table.count(&mut conn).await?, 0);
    table.cleanup(&mut conn).await;
    Ok(())
}

#[compio::test]
async fn transaction_implicit_commit_with_return_value() -> Result<(), Error> {
    let mut conn = get_conn().await?;
    let table = TestTable::new(&mut conn).await?;
    let sql = table.insert_sql();

    // Return Ok with a value without explicit commit
    let result: i32 = conn
        .transaction(async |conn, _tx| {
            conn.exec_drop(sql.as_str(), (42,)).await?;
            Ok::<_, Error>(123)
        })
        .await?;

    assert_eq!(result, 123);
    assert_eq!(table.count(&mut conn).await?, 1);
    table.cleanup(&mut conn).await;
    Ok(())
}

#[compio::test]
async fn transaction_implicit_commit_multiple_inserts() -> Result<(), Error> {
    let mut conn = get_conn().await?;
    let table = TestTable::new(&mut conn).await?;
    let sql = table.insert_sql();

    conn.transaction(async |conn, _tx| {
        for i in 1..=5 {
            conn.exec_drop(sql.as_str(), (i,)).await?;
        }
        Ok::<_, Error>(())
    })
    .await?;

    assert_eq!(table.count(&mut conn).await?, 5);
    table.cleanup(&mut conn).await;
    Ok(())
}

#[compio::test]
async fn transaction_implicit_rollback_partial_work() -> Result<(), Error> {
    let mut conn = get_conn().await?;
    let table = TestTable::new(&mut conn).await?;
    let sql = table.insert_sql();

    let result: Result<(), Error> = conn
        .transaction(async |conn, _tx| {
            // Do some work
            conn.exec_drop(sql.as_str(), (1,)).await?;
            conn.exec_drop(sql.as_str(), (2,)).await?;
            // Then fail
            Err(Error::InvalidUsage("intentional error".into()))
        })
        .await;

    assert!(result.is_err());
    // All work should be rolled back
    assert_eq!(table.count(&mut conn).await?, 0);
    table.cleanup(&mut conn).await;
    Ok(())
}

#[compio::test]
async fn transaction_connection_usable_after_implicit_commit() -> Result<(), Error> {
    let mut conn = get_conn().await?;
    let table = TestTable::new(&mut conn).await?;
    let sql = table.insert_sql();

    // First transaction with implicit commit
    conn.transaction(async |conn, _tx| {
        conn.exec_drop(sql.as_str(), (1,)).await?;
        Ok::<_, Error>(())
    })
    .await?;

    // Connection should be usable for another transaction
    conn.transaction(async |conn, _tx| {
        conn.exec_drop(sql.as_str(), (2,)).await?;
        Ok::<_, Error>(())
    })
    .await?;

    assert_eq!(table.count(&mut conn).await?, 2);
    table.cleanup(&mut conn).await;
    Ok(())
}

#[compio::test]
async fn transaction_connection_usable_after_implicit_rollback() -> Result<(), Error> {
    let mut conn = get_conn().await?;
    let table = TestTable::new(&mut conn).await?;
    let sql = table.insert_sql();

    // First transaction with implicit rollback
    let _: Result<(), Error> = conn
        .transaction(async |conn, _tx| {
            conn.exec_drop(sql.as_str(), (1,)).await?;
            Err(Error::InvalidUsage("intentional error".into()))
        })
        .await;

    // Connection should be usable for another transaction
    conn.transaction(async |conn, _tx| {
        conn.exec_drop(sql.as_str(), (2,)).await?;
        Ok::<_, Error>(())
    })
    .await?;

    assert_eq!(table.count(&mut conn).await?, 1);
    table.cleanup(&mut conn).await;
    Ok(())
}

#[compio::test]
async fn transaction_not_in_transaction_after_implicit_commit() -> Result<(), Error> {
    let mut conn = get_conn().await?;

    conn.transaction(async |conn, _tx| {
        assert!(conn.in_transaction());
        Ok::<_, Error>(())
    })
    .await?;

    assert!(!conn.in_transaction());
    Ok(())
}

#[compio::test]
async fn transaction_not_in_transaction_after_implicit_rollback() -> Result<(), Error> {
    let mut conn = get_conn().await?;

    let _: Result<(), Error> = conn
        .transaction(async |_conn, _tx| Err(Error::InvalidUsage("intentional error".into())))
        .await;

    assert!(!conn.in_transaction());
    Ok(())
}

async fn catch_unwind<F: Future>(future: F) -> std::thread::Result<F::Output> {
    let mut future = std::pin::pin!(future);
    std::future::poll_fn(|cx| {
        match std::panic::catch_unwind(AssertUnwindSafe(|| future.as_mut().poll(cx))) {
            Ok(Poll::Ready(output)) => Poll::Ready(Ok(output)),
            Ok(Poll::Pending) => Poll::Pending,
            Err(payload) => Poll::Ready(Err(payload)),
        }
    })
    .await
}

#[compio::test]
#[expect(clippy::panic)]
async fn transaction_closure_panic_marks_connection_broken() -> Result<(), Error> {
    let mut conn = get_conn().await?;

    let panicked = catch_unwind(conn.transaction::<_, (), Error>(async |conn, _tx| {
        conn.query_drop("SELECT 1").await?;
        panic!("intentional panic");
    }))
    .await;

    panicked.unwrap_err();
    assert!(conn.is_broken());
    let result = conn.query_drop("SELECT 1").await;
    assert!(matches!(result, Err(Error::ConnectionBroken)), "{result:?}");
    Ok(())
}

#[compio::test]
async fn transaction_cancelled_in_closure_marks_connection_broken() -> Result<(), Error> {
    let mut conn = get_conn().await?;

    let cancelled = compio::time::timeout(
        Duration::from_millis(100),
        conn.transaction(async |conn, _tx| {
            conn.query_drop("SELECT 1").await?;
            std::future::pending::<()>().await;
            Ok::<_, Error>(())
        }),
    )
    .await;

    assert!(cancelled.is_err(), "{cancelled:?}");
    assert!(conn.is_broken());
    let result = conn.query_drop("SELECT 1").await;
    assert!(matches!(result, Err(Error::ConnectionBroken)), "{result:?}");
    Ok(())
}

#[compio::test]
async fn transaction_closure_error_keeps_connection_usable() -> Result<(), Error> {
    let mut conn = get_conn().await?;

    let result = conn
        .transaction(async |conn, _tx| conn.query_drop("SELECT 1/0").await)
        .await;

    assert!(result.is_err(), "{result:?}");
    assert!(!conn.is_broken());
    assert!(!conn.in_transaction());
    let rows: Vec<(i32,)> = conn.query_collect("SELECT 1").await?;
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

#[compio::test]
async fn transaction_ended_by_query_returns_error() -> Result<(), Error> {
    for sql in ["COMMIT", "ROLLBACK", "END"] {
        let mut conn = get_conn().await?;
        let result = conn
            .transaction(async |conn, _tx| conn.query_drop(sql).await)
            .await;
        assert_transaction_ended_by_query(&conn, &result);

        let mut conn = get_conn().await?;
        let result = conn
            .transaction(async |conn, _tx| conn.exec_drop(sql, ()).await)
            .await;
        assert_transaction_ended_by_query(&conn, &result);

        let mut conn = get_conn().await?;
        let result = conn
            .transaction(async |conn, tx| {
                let mut portal = tx.exec_portal_named(conn, sql, ()).await?;
                portal.exec(conn, 0, &mut DropHandler::new()).await
            })
            .await;
        assert_transaction_ended_by_query(&conn, &result);

        let mut conn = get_conn().await?;
        let result = conn
            .transaction(async |conn, _tx| {
                conn.pipeline(async |p| {
                    p.exec(sql, ())?;
                    p.sync();
                    p.read_drop().await
                })
                .await
            })
            .await;
        assert_transaction_ended_by_query(&conn, &result);
    }
    Ok(())
}

#[compio::test]
async fn transaction_failed_then_rollback_by_query_returns_error() -> Result<(), Error> {
    let mut conn = get_conn().await?;
    let result = conn
        .transaction(async |conn, _tx| {
            conn.query_drop("SELECT 1/0").await.unwrap_err();
            conn.query_drop("ROLLBACK").await
        })
        .await;
    assert_transaction_ended_by_query(&conn, &result);
    Ok(())
}

#[compio::test]
async fn transaction_ignoring_commit_by_query_error_returns_error() -> Result<(), Error> {
    let mut conn = get_conn().await?;
    let table = TestTable::new(&mut conn).await?;
    let sql = table.insert_sql();

    let result = conn
        .transaction(async |conn, _tx| {
            conn.exec_drop(sql.as_str(), (1,)).await?;
            let _ = conn.query_drop("COMMIT").await;
            let insert = conn.exec_drop(sql.as_str(), (2,)).await;
            assert!(matches!(insert, Err(Error::ConnectionBroken)), "{insert:?}");
            Ok::<_, Error>(())
        })
        .await;
    assert!(matches!(result, Err(Error::ConnectionBroken)), "{result:?}");

    let mut conn = get_conn().await?;
    assert_eq!(table.count(&mut conn).await?, 1);
    table.cleanup(&mut conn).await;
    Ok(())
}

#[compio::test]
async fn transaction_allows_savepoint_and_transaction_after_commit() -> Result<(), Error> {
    let mut conn = get_conn().await?;

    conn.transaction(async |conn, tx| {
        conn.query_drop("SAVEPOINT s").await?;
        conn.query_drop("SELECT 1/0").await.unwrap_err();
        conn.query_drop("ROLLBACK TO s").await?;
        conn.query_drop("RELEASE s").await?;
        tx.commit(conn).await?;
        conn.query_drop("SELECT 1").await?;
        conn.query_drop("BEGIN").await?;
        conn.query_drop("ROLLBACK").await
    })
    .await?;

    conn.query_drop("BEGIN").await?;
    conn.query_drop("COMMIT").await?;
    assert!(!conn.is_broken());
    Ok(())
}
