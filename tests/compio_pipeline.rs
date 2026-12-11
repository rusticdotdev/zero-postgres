//! Integration tests for the async Pipeline API (compio).

#![cfg(feature = "compio")]
#![allow(clippy::panic_in_result_fn, clippy::shadow_unrelated)]

use std::env;
#[cfg(feature = "lowlevel")]
use std::panic::AssertUnwindSafe;
use std::sync::mpsc;
#[cfg(feature = "lowlevel")]
use std::task::Poll;
use std::thread;
use std::time::Duration;
use zero_postgres::Error;
#[cfg(feature = "lowlevel")]
use zero_postgres::TypeRegistry;
use zero_postgres::compio::Conn;
#[cfg(feature = "lowlevel")]
use zero_postgres::handler::ExtendedHandler;
#[cfg(feature = "lowlevel")]
use zero_postgres::protocol::backend::query::{CommandComplete, DataRow, RowDescription};

async fn get_conn() -> Result<Conn, Error> {
    let db_url =
        env::var("DATABASE_URL").unwrap_or_else(|_| "postgres://localhost/postgres".to_string());
    Conn::new(db_url.as_str()).await
}

async fn verify_connection(conn: &mut Conn) -> Result<(), Error> {
    let result: Vec<(i32,)> = conn.query_collect("SELECT 7919").await?;
    assert_eq!(result[0].0, 7919);
    Ok(())
}

#[compio::test]
async fn pipeline_exec() -> Result<(), Error> {
    let mut conn = get_conn().await?;

    let result = conn
        .pipeline(async |p| {
            p.exec("SELECT $1::int as num, $2::text as txt", (42, "hello"))?;
            p.sync().await?;
            let rows: Vec<(i32, String)> = p.read_collect().await?;
            Ok::<_, Error>(rows)
        })
        .await?;

    assert_eq!(result.len(), 1);
    assert_eq!(result[0], (42, "hello".to_string()));
    verify_connection(&mut conn).await?;
    Ok(())
}

#[compio::test]
async fn pipeline_multiple_execs() -> Result<(), Error> {
    let mut conn = get_conn().await?;

    let (r1, r2, r3) = conn
        .pipeline(async |p| {
            p.exec("SELECT $1::int", (1,))?;
            p.exec("SELECT $1::int", (2,))?;
            p.exec("SELECT $1::int", (3,))?;

            p.sync().await?;

            let r1: Vec<(i32,)> = p.read_collect().await?;
            let r2: Vec<(i32,)> = p.read_collect().await?;
            let r3: Vec<(i32,)> = p.read_collect().await?;

            Ok::<_, Error>((r1, r2, r3))
        })
        .await?;

    assert_eq!(r1, vec![(1,)]);
    assert_eq!(r2, vec![(2,)]);
    assert_eq!(r3, vec![(3,)]);
    verify_connection(&mut conn).await?;
    Ok(())
}

#[compio::test]
async fn pipeline_no_rows() -> Result<(), Error> {
    let mut conn = get_conn().await?;

    let result: Vec<(i32,)> = conn
        .pipeline(async |p| {
            p.exec("SELECT 1 WHERE false", ())?;
            p.sync().await?;
            p.read_collect().await
        })
        .await?;

    assert!(result.is_empty());
    verify_connection(&mut conn).await?;
    Ok(())
}

#[compio::test]
async fn pipeline_multiple_rows() -> Result<(), Error> {
    let mut conn = get_conn().await?;

    let result: Vec<(i32,)> = conn
        .pipeline(async |p| {
            p.exec("SELECT * FROM (VALUES (1), (2), (3)) AS t(n)", ())?;
            p.sync().await?;
            p.read_collect().await
        })
        .await?;

    assert_eq!(result, vec![(1,), (2,), (3,)]);
    verify_connection(&mut conn).await?;
    Ok(())
}

#[compio::test]
async fn pipeline_with_prepared() -> Result<(), Error> {
    let mut conn = get_conn().await?;

    let stmt = conn.prepare("SELECT $1::int * 2").await?;

    let (r1, r2) = conn
        .pipeline(async |p| {
            p.exec(&stmt, (5,))?;
            p.exec(&stmt, (10,))?;

            p.sync().await?;

            let r1: Vec<(i32,)> = p.read_collect().await?;
            let r2: Vec<(i32,)> = p.read_collect().await?;

            Ok::<_, Error>((r1, r2))
        })
        .await?;

    assert_eq!(r1, vec![(10,)]);
    assert_eq!(r2, vec![(20,)]);
    verify_connection(&mut conn).await?;
    Ok(())
}

#[compio::test]
async fn pipeline_read_without_queued_statement() -> Result<(), Error> {
    let mut conn = get_conn().await?;

    let (before_exec, rows, after_read) = conn
        .pipeline(async |p| {
            let before_exec = p.read_drop().await;
            p.exec("SELECT 1", ())?;
            let rows: Vec<(i32,)> = p.read_collect().await?;
            let after_read = p.read_drop().await;
            Ok::<_, Error>((before_exec, rows, after_read))
        })
        .await?;

    assert!(
        matches!(before_exec, Err(Error::InvalidUsage(_))),
        "{before_exec:?}"
    );
    assert_eq!(rows, [(1,)]);
    assert!(
        matches!(after_read, Err(Error::InvalidUsage(_))),
        "{after_read:?}"
    );
    assert!(!conn.is_broken());
    verify_connection(&mut conn).await?;
    Ok(())
}

#[compio::test]
async fn pipeline_sql_error() -> Result<(), Error> {
    let mut conn = get_conn().await?;

    let result = conn
        .pipeline(async |p| {
            p.exec("SELECT 1/0", ())?;

            p.sync().await?;

            let result: Result<Vec<(i32,)>, _> = p.read_collect().await;
            assert!(result.is_err());
            let err = result.unwrap_err();
            assert!(
                err.to_string().contains("division by zero"),
                "Expected 'division by zero' error, got: {}",
                err
            );

            Ok::<_, Error>(())
        })
        .await;

    result?;
    verify_connection(&mut conn).await?;
    Ok(())
}

#[compio::test]
async fn pipeline_aborted_state() -> Result<(), Error> {
    let mut conn = get_conn().await?;

    let result = conn
        .pipeline(async |p| {
            p.exec("SELECT 1", ())?;
            p.exec("SELECT 1/0", ())?;
            p.exec("SELECT 2", ())?;

            p.sync().await?;

            let r1: Vec<(i32,)> = p.read_collect().await?;
            assert_eq!(r1, vec![(1,)]);

            let result: Result<Vec<(i32,)>, _> = p.read_collect().await;
            result.unwrap_err();

            let result3: Result<Vec<(i32,)>, _> = p.read_collect().await;
            assert!(result3.is_err());
            let err = result3.unwrap_err();
            assert!(
                err.to_string().contains("aborted"),
                "Expected 'aborted' error, got: {}",
                err
            );

            Ok::<_, Error>(())
        })
        .await;

    result?;
    verify_connection(&mut conn).await?;
    Ok(())
}

#[compio::test]
async fn pipeline_insert() -> Result<(), Error> {
    let mut conn = get_conn().await?;

    conn.query_drop("DROP TABLE IF EXISTS _pipeline_insert_test_compio")
        .await?;
    conn.query_drop("CREATE TEMP TABLE _pipeline_insert_test_compio (id int, name text)")
        .await?;

    conn.pipeline(async |p| {
        p.exec(
            "INSERT INTO _pipeline_insert_test_compio VALUES ($1, $2)",
            (1, "alice"),
        )?;
        p.exec(
            "INSERT INTO _pipeline_insert_test_compio VALUES ($1, $2)",
            (2, "bob"),
        )?;

        p.sync().await?;

        p.read_drop().await?;
        p.read_drop().await?;

        Ok::<_, Error>(())
    })
    .await?;

    let rows: Vec<(i32, String)> = conn
        .query_collect("SELECT id, name FROM _pipeline_insert_test_compio ORDER BY id")
        .await?;
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0], (1, "alice".to_string()));
    assert_eq!(rows[1], (2, "bob".to_string()));
    verify_connection(&mut conn).await?;
    Ok(())
}

#[compio::test]
async fn pipeline_insert_returning() -> Result<(), Error> {
    let mut conn = get_conn().await?;

    conn.query_drop("DROP TABLE IF EXISTS _pipeline_returning_test_compio")
        .await?;
    conn.query_drop(
        "CREATE TEMP TABLE _pipeline_returning_test_compio (id serial PRIMARY KEY, name text)",
    )
    .await?;

    let (r1, r2) = conn
        .pipeline(async |p| {
            p.exec(
                "INSERT INTO _pipeline_returning_test_compio (name) VALUES ($1) RETURNING id",
                ("alice",),
            )?;
            p.exec(
                "INSERT INTO _pipeline_returning_test_compio (name) VALUES ($1) RETURNING id",
                ("bob",),
            )?;

            p.sync().await?;

            let r1: Vec<(i32,)> = p.read_collect().await?;
            let r2: Vec<(i32,)> = p.read_collect().await?;

            Ok::<_, Error>((r1, r2))
        })
        .await?;

    assert_eq!(r1.len(), 1);
    assert_eq!(r2.len(), 1);
    assert!(r1[0].0 < r2[0].0);
    verify_connection(&mut conn).await?;
    Ok(())
}

#[compio::test]
async fn pipeline_empty() -> Result<(), Error> {
    let mut conn = get_conn().await?;

    conn.pipeline(async |p| {
        p.sync().await?;
        Ok::<_, Error>(())
    })
    .await?;
    verify_connection(&mut conn).await?;
    Ok(())
}

#[compio::test]
async fn pipeline_pending_count() -> Result<(), Error> {
    let mut conn = get_conn().await?;

    conn.pipeline(async |p| {
        assert_eq!(p.pending_count(), 0);

        p.exec("SELECT 1", ())?;
        assert_eq!(p.pending_count(), 1);

        p.exec("SELECT 2", ())?;
        assert_eq!(p.pending_count(), 2);

        p.sync().await?;

        let _: Vec<(i32,)> = p.read_collect().await?;
        assert_eq!(p.pending_count(), 1);

        let _: Vec<(i32,)> = p.read_collect().await?;
        assert_eq!(p.pending_count(), 0);

        Ok::<_, Error>(())
    })
    .await?;
    verify_connection(&mut conn).await?;
    Ok(())
}

#[compio::test]
async fn pipeline_read_first() -> Result<(), Error> {
    let mut conn = get_conn().await?;

    let result = conn
        .pipeline(async |p| {
            p.exec("SELECT 42::int", ())?;
            p.sync().await?;
            p.read_first::<(i32,)>().await
        })
        .await?;

    assert_eq!(result, Some((42,)));
    verify_connection(&mut conn).await?;
    Ok(())
}

#[compio::test]
async fn pipeline_read_first_empty() -> Result<(), Error> {
    let mut conn = get_conn().await?;

    let result = conn
        .pipeline(async |p| {
            p.exec("SELECT 1 WHERE false", ())?;
            p.sync().await?;
            p.read_first::<(i32,)>().await
        })
        .await?;

    assert_eq!(result, None);
    verify_connection(&mut conn).await?;
    Ok(())
}

#[compio::test]
async fn pipeline_auto_flush_basic() -> Result<(), Error> {
    let mut conn = get_conn().await?;

    let (r1, r2) = conn
        .pipeline(async |p| {
            p.exec("SELECT $1::int", (1,))?;
            p.exec("SELECT $1::int", (2,))?;
            let r1: Vec<(i32,)> = p.read_collect().await?;
            let r2: Vec<(i32,)> = p.read_collect().await?;
            Ok::<_, Error>((r1, r2))
        })
        .await?;

    assert_eq!(r1, vec![(1,)]);
    assert_eq!(r2, vec![(2,)]);
    verify_connection(&mut conn).await?;
    Ok(())
}

#[compio::test]
async fn pipeline_interleaved_exec_read() -> Result<(), Error> {
    let mut conn = get_conn().await?;

    let (r1, r2, r3, r4) = conn
        .pipeline(async |p| {
            p.exec("SELECT $1::int", (1,))?;
            p.exec("SELECT $1::int", (2,))?;

            let r1: Vec<(i32,)> = p.read_collect().await?;
            let r2: Vec<(i32,)> = p.read_collect().await?;

            p.exec("SELECT $1::int", (3,))?;
            p.exec("SELECT $1::int", (4,))?;

            let r3: Vec<(i32,)> = p.read_collect().await?;
            let r4: Vec<(i32,)> = p.read_collect().await?;

            Ok::<_, Error>((r1, r2, r3, r4))
        })
        .await?;

    assert_eq!(r1, vec![(1,)]);
    assert_eq!(r2, vec![(2,)]);
    assert_eq!(r3, vec![(3,)]);
    assert_eq!(r4, vec![(4,)]);
    verify_connection(&mut conn).await?;
    Ok(())
}

#[compio::test]
async fn pipeline_partial_read_then_exec() -> Result<(), Error> {
    let mut conn = get_conn().await?;

    let (r1, r2, r3, r4, r5) = conn
        .pipeline(async |p| {
            p.exec("SELECT $1::int", (1,))?;
            p.exec("SELECT $1::int", (2,))?;
            p.exec("SELECT $1::int", (3,))?;

            let r1: Vec<(i32,)> = p.read_collect().await?;

            p.exec("SELECT $1::int", (4,))?;
            p.exec("SELECT $1::int", (5,))?;

            let r2: Vec<(i32,)> = p.read_collect().await?;
            let r3: Vec<(i32,)> = p.read_collect().await?;
            let r4: Vec<(i32,)> = p.read_collect().await?;
            let r5: Vec<(i32,)> = p.read_collect().await?;

            Ok::<_, Error>((r1, r2, r3, r4, r5))
        })
        .await?;

    assert_eq!(r1, vec![(1,)]);
    assert_eq!(r2, vec![(2,)]);
    assert_eq!(r3, vec![(3,)]);
    assert_eq!(r4, vec![(4,)]);
    assert_eq!(r5, vec![(5,)]);
    verify_connection(&mut conn).await?;
    Ok(())
}

#[compio::test]
async fn pipeline_multiple_batches_with_error() -> Result<(), Error> {
    let mut conn = get_conn().await?;

    let result = conn
        .pipeline(async |p| {
            p.exec("SELECT $1::int", (1,))?;
            p.exec("SELECT $1::int", (2,))?;

            let r1: Vec<(i32,)> = p.read_collect().await?;
            let r2: Vec<(i32,)> = p.read_collect().await?;

            assert_eq!(r1, vec![(1,)]);
            assert_eq!(r2, vec![(2,)]);

            p.exec("SELECT $1::int", (3,))?;
            p.exec("SELECT 1/0", ())?;
            p.exec("SELECT $1::int", (5,))?;

            let r3: Vec<(i32,)> = p.read_collect().await?;
            assert_eq!(r3, vec![(3,)]);

            let result4: Result<Vec<(i32,)>, _> = p.read_collect().await;
            result4.unwrap_err();

            let result5: Result<Vec<(i32,)>, _> = p.read_collect().await;
            assert!(result5.is_err());
            assert!(result5.unwrap_err().to_string().contains("aborted"));

            Ok::<_, Error>(())
        })
        .await;

    result?;
    verify_connection(&mut conn).await?;
    Ok(())
}

#[compio::test]
async fn pipeline_error_recovery_new_batch() -> Result<(), Error> {
    let mut conn = get_conn().await?;

    let _ = conn
        .pipeline(async |p| {
            p.exec("SELECT 1/0", ())?;
            let _: Result<Vec<(i32,)>, _> = p.read_collect().await;
            Ok::<_, Error>(())
        })
        .await;

    let result = conn
        .pipeline(async |p| {
            p.exec("SELECT $1::int", (100,))?;
            let r1: Vec<(i32,)> = p.read_collect().await?;
            Ok::<_, Error>(r1)
        })
        .await?;

    assert_eq!(result, vec![(100,)]);
    verify_connection(&mut conn).await?;
    Ok(())
}

#[compio::test]
async fn pipeline_explicit_flush() -> Result<(), Error> {
    let mut conn = get_conn().await?;

    let (r1, r2) = conn
        .pipeline(async |p| {
            p.exec("SELECT $1::int", (1,))?;
            p.exec("SELECT $1::int", (2,))?;

            p.flush().await?;

            let r1: Vec<(i32,)> = p.read_collect().await?;
            let r2: Vec<(i32,)> = p.read_collect().await?;

            Ok::<_, Error>((r1, r2))
        })
        .await?;

    assert_eq!(r1, vec![(1,)]);
    assert_eq!(r2, vec![(2,)]);
    verify_connection(&mut conn).await?;
    Ok(())
}

#[compio::test]
async fn pipeline_complex_interleave() -> Result<(), Error> {
    let mut conn = get_conn().await?;

    let results = conn
        .pipeline(async |p| {
            let mut results = Vec::new();

            for i in 1..=5 {
                p.exec("SELECT $1::int", (i,))?;
                let r: Vec<(i32,)> = p.read_collect().await?;
                results.push(r[0].0);
            }

            Ok::<_, Error>(results)
        })
        .await?;

    assert_eq!(results, vec![1, 2, 3, 4, 5]);
    verify_connection(&mut conn).await?;
    Ok(())
}

#[compio::test]
async fn pipeline_continue_after_error_batch() -> Result<(), Error> {
    let mut conn = get_conn().await?;

    let (r1, r4, r5) = conn
        .pipeline(async |p| {
            p.exec("SELECT $1::int", (1,))?;
            p.exec("SELECT 1/0", ())?;
            p.exec("SELECT $1::int", (3,))?;

            let r1: Vec<(i32,)> = p.read_collect().await?;
            assert_eq!(r1, vec![(1,)]);

            let result2: Result<Vec<(i32,)>, _> = p.read_collect().await;
            result2.unwrap_err();

            let result3: Result<Vec<(i32,)>, _> = p.read_collect().await;
            result3.unwrap_err();

            p.sync().await?;
            p.exec("SELECT $1::int", (4,))?;
            p.exec("SELECT $1::int", (5,))?;

            let r4: Vec<(i32,)> = p.read_collect().await?;
            let r5: Vec<(i32,)> = p.read_collect().await?;

            Ok::<_, Error>((r1, r4, r5))
        })
        .await?;

    assert_eq!(r1, vec![(1,)]);
    assert_eq!(r4, vec![(4,)]);
    assert_eq!(r5, vec![(5,)]);
    verify_connection(&mut conn).await?;
    Ok(())
}

#[compio::test]
async fn pipeline_terminated_backend_returns_server_fatal_error() -> Result<(), Error> {
    let mut conn = get_conn().await?;

    let result = conn
        .pipeline(async |p| {
            p.exec("SELECT pg_terminate_backend(pg_backend_pid())", ())?;
            Ok::<_, Error>(p.read_drop().await)
        })
        .await?;

    assert!(
        matches!(&result, Err(Error::Server(server)) if server.sqlstate_code() == "57P01"),
        "{result:?}"
    );
    assert!(conn.is_broken());
    Ok(())
}

#[cfg(feature = "lowlevel")]
struct PanicHandler;

#[cfg(feature = "lowlevel")]
impl ExtendedHandler for PanicHandler {
    type Error = Error;

    #[expect(clippy::panic)]
    fn row(
        &mut self,
        _cols: RowDescription<'_>,
        _row: DataRow<'_>,
        _registry: &TypeRegistry,
    ) -> Result<(), Error> {
        std::panic::panic_any("handler panic")
    }
}

#[cfg(feature = "lowlevel")]
#[derive(Debug, Default, Clone, Copy, PartialEq)]
struct CallCounts {
    result_start: usize,
    row: usize,
    result_end: usize,
}

#[cfg(feature = "lowlevel")]
impl ExtendedHandler for CallCounts {
    type Error = Error;

    fn result_start(&mut self, _cols: RowDescription<'_>) -> Result<(), Error> {
        self.result_start += 1;
        Ok(())
    }

    fn row(
        &mut self,
        _cols: RowDescription<'_>,
        _row: DataRow<'_>,
        _registry: &TypeRegistry,
    ) -> Result<(), Error> {
        self.row += 1;
        Ok(())
    }

    fn result_end(&mut self, _complete: CommandComplete<'_>) -> Result<(), Error> {
        self.result_end += 1;
        Ok(())
    }
}

#[cfg(feature = "lowlevel")]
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

#[cfg(feature = "lowlevel")]
#[compio::test]
async fn pipeline_read_handler_panic_marks_connection_broken() -> Result<(), Error> {
    let mut conn = get_conn().await?;

    let panicked = catch_unwind(conn.pipeline(async |p| {
        p.exec("SELECT generate_series(1, 3)", ())?;
        p.flush().await?;
        p.read(&mut PanicHandler).await
    }))
    .await;

    panicked.unwrap_err();
    assert!(conn.is_broken());
    let next = conn.query_collect::<(i32,)>("SELECT 1").await;
    assert!(matches!(next, Err(Error::ConnectionBroken)), "{next:?}");
    let pipeline = conn
        .pipeline(async |p| {
            p.exec("SELECT 1", ())?;
            p.read_drop().await
        })
        .await;
    assert!(
        matches!(pipeline, Err(Error::ConnectionBroken)),
        "{pipeline:?}"
    );
    Ok(())
}

#[compio::test]
async fn pipeline_cleanup_sends_sync_for_flushed_statements() -> Result<(), Error> {
    let mut conn = get_conn().await?;
    conn.query_drop("CREATE TEMP TABLE _pipeline_cleanup_sync_test_compio (id int)")
        .await?;

    conn.pipeline(async |p| {
        p.exec("SELECT 1", ())?;
        p.sync().await?;
        p.exec(
            "INSERT INTO _pipeline_cleanup_sync_test_compio VALUES (1)",
            (),
        )?;
        p.flush().await?;
        Ok::<_, Error>(())
    })
    .await?;

    assert!(!conn.is_broken());
    let failing = conn.query_drop("SELECT 1/0").await;
    assert!(
        matches!(&failing, Err(Error::Server(server)) if server.sqlstate_code() == "22012"),
        "{failing:?}"
    );
    let rows: Vec<(i32,)> = conn
        .query_collect("SELECT id FROM _pipeline_cleanup_sync_test_compio")
        .await?;
    assert_eq!(rows, [(1,)]);
    verify_connection(&mut conn).await?;
    Ok(())
}

#[compio::test]
async fn pipeline_cleanup_after_unread_failed_statement_with_sync() -> Result<(), Error> {
    let mut conn = get_conn().await?;

    let result = compio::time::timeout(
        Duration::from_secs(5),
        conn.pipeline(async |p| {
            p.exec("SELECT 1/0", ())?;
            p.exec("SELECT 2", ())?;
            p.sync().await?;
            Ok::<_, Error>(())
        }),
    )
    .await
    .expect("pipeline did not finish within 5 seconds");

    assert!(result.is_ok(), "{result:?}");
    assert!(!conn.is_broken());
    let rows: Vec<(i32,)> = conn.exec_collect("SELECT $1::int", (3_i32,)).await?;
    assert_eq!(rows, [(3,)]);
    verify_connection(&mut conn).await?;
    Ok(())
}

#[compio::test]
async fn pipeline_cleanup_after_unread_failed_statement_without_sync() -> Result<(), Error> {
    let mut conn = get_conn().await?;

    let result = compio::time::timeout(
        Duration::from_secs(5),
        conn.pipeline(async |p| {
            p.exec("SELECT 1/0", ())?;
            p.exec("SELECT 2", ())?;
            Ok::<_, Error>(())
        }),
    )
    .await
    .expect("pipeline did not finish within 5 seconds");

    assert!(result.is_ok(), "{result:?}");
    assert!(!conn.is_broken());
    let rows: Vec<(i32,)> = conn.exec_collect("SELECT $1::int", (3_i32,)).await?;
    assert_eq!(rows, [(3,)]);
    verify_connection(&mut conn).await?;
    Ok(())
}

#[compio::test]
async fn pipeline_sync_before_any_statement() -> Result<(), Error> {
    let mut conn = get_conn().await?;

    let rows = conn
        .pipeline(async |p| {
            p.sync().await?;
            p.exec("SELECT 5", ())?;
            p.read_collect::<(i32,)>().await
        })
        .await?;

    assert_eq!(rows, [(5,)]);
    assert!(!conn.is_broken());
    let rows = conn
        .pipeline(async |p| {
            p.sync().await?;
            p.sync().await?;
            p.exec("SELECT 6", ())?;
            p.sync().await?;
            p.read_collect::<(i32,)>().await
        })
        .await?;
    assert_eq!(rows, [(6,)]);
    verify_connection(&mut conn).await?;
    Ok(())
}

#[compio::test]
async fn pipeline_failed_statement_read_after_flush() -> Result<(), Error> {
    let mut conn = get_conn().await?;

    let (failed, aborted_after_error, rows, aborted_after_sync) = compio::time::timeout(
        Duration::from_secs(5),
        conn.pipeline(async |p| {
            p.exec("SELECT 1/0", ())?;
            p.flush().await?;
            let failed = p.read_drop().await;
            let aborted_after_error = p.is_aborted();
            p.sync().await?;
            p.exec("SELECT 6", ())?;
            let rows = p.read_collect::<(i32,)>().await?;
            Ok::<_, Error>((failed, aborted_after_error, rows, p.is_aborted()))
        }),
    )
    .await
    .expect("pipeline did not finish within 5 seconds")?;

    assert!(
        matches!(&failed, Err(Error::Server(server)) if server.sqlstate_code() == "22012"),
        "{failed:?}"
    );
    assert!(aborted_after_error);
    assert_eq!(rows, [(6,)]);
    assert!(!aborted_after_sync);
    assert!(!conn.is_broken());
    verify_connection(&mut conn).await?;
    Ok(())
}

#[cfg(feature = "lowlevel")]
#[compio::test]
async fn pipeline_read_calls_result_start_like_exec() -> Result<(), Error> {
    let mut conn = get_conn().await?;
    conn.query_drop("CREATE TEMP TABLE _pipeline_result_start_test_compio (id int)")
        .await?;
    let select = conn.prepare("SELECT generate_series(1, $1)").await?;
    let insert = conn
        .prepare("INSERT INTO _pipeline_result_start_test_compio VALUES ($1)")
        .await?;

    let mut exec_select = CallCounts::default();
    conn.exec("SELECT generate_series(1, 2)", (), &mut exec_select)
        .await?;
    let mut exec_insert = CallCounts::default();
    conn.exec(
        "INSERT INTO _pipeline_result_start_test_compio VALUES (1)",
        (),
        &mut exec_insert,
    )
    .await?;

    let counts = conn
        .pipeline(async |p| {
            p.exec("SELECT generate_series(1, 2)", ())?;
            p.exec(&select, (2_i32,))?;
            p.exec(
                "INSERT INTO _pipeline_result_start_test_compio VALUES (2)",
                (),
            )?;
            p.exec(&insert, (3_i32,))?;
            p.sync().await?;
            let mut counts: [CallCounts; 4] = Default::default();
            for count in &mut counts {
                p.read(count).await?;
            }
            Ok::<_, Error>(counts)
        })
        .await?;

    let two_rows = CallCounts {
        result_start: 1,
        row: 2,
        result_end: 1,
    };
    let no_data = CallCounts {
        result_start: 0,
        row: 0,
        result_end: 1,
    };
    assert_eq!(exec_select, two_rows);
    assert_eq!(exec_insert, no_data);
    assert_eq!(counts, [exec_select, exec_select, exec_insert, exec_insert]);
    verify_connection(&mut conn).await?;
    Ok(())
}

#[compio::test]
async fn pipeline_unfinished_closure_marks_connection_broken() -> Result<(), Error> {
    let mut conn = get_conn().await?;

    let cancelled = compio::time::timeout(
        Duration::from_millis(100),
        conn.pipeline(async |p| {
            p.exec("SELECT 1", ())?;
            p.flush().await?;
            p.read_drop().await?;
            compio::time::sleep(Duration::from_secs(10)).await;
            Ok::<_, Error>(())
        }),
    )
    .await;

    assert!(cancelled.is_err(), "{cancelled:?}");
    assert!(conn.is_broken());
    let next = conn.query_drop("SELECT 1").await;
    assert!(matches!(next, Err(Error::ConnectionBroken)), "{next:?}");
    Ok(())
}

#[compio::test]
async fn pipeline_read_does_not_commit() -> Result<(), Error> {
    let mut conn = get_conn().await?;
    conn.query_drop("CREATE TEMP TABLE _pipeline_read_commit_test_compio (id int)")
        .await?;

    let failed = conn
        .pipeline(async |p| {
            p.exec(
                "INSERT INTO _pipeline_read_commit_test_compio VALUES (1)",
                (),
            )?;
            p.read_drop().await?;
            p.exec("SELECT 1/0", ())?;
            Ok::<_, Error>(p.read_drop().await)
        })
        .await?;

    assert!(
        matches!(&failed, Err(Error::Server(server)) if server.sqlstate_code() == "22012"),
        "{failed:?}"
    );
    assert!(!conn.is_broken());
    let rows: Vec<(i32,)> = conn
        .query_collect("SELECT id FROM _pipeline_read_commit_test_compio")
        .await?;
    assert_eq!(rows, []);
    verify_connection(&mut conn).await?;
    Ok(())
}

#[compio::test]
async fn pipeline_sync_commits_before_later_failure() -> Result<(), Error> {
    let mut conn = get_conn().await?;
    conn.query_drop("CREATE TEMP TABLE _pipeline_sync_commit_test_compio (id int)")
        .await?;

    let failed = conn
        .pipeline(async |p| {
            p.exec(
                "INSERT INTO _pipeline_sync_commit_test_compio VALUES (1)",
                (),
            )?;
            p.read_drop().await?;
            p.sync().await?;
            p.exec("SELECT 1/0", ())?;
            Ok::<_, Error>(p.read_drop().await)
        })
        .await?;

    assert!(
        matches!(&failed, Err(Error::Server(server)) if server.sqlstate_code() == "22012"),
        "{failed:?}"
    );
    assert!(!conn.is_broken());
    let rows: Vec<(i32,)> = conn
        .query_collect("SELECT id FROM _pipeline_sync_commit_test_compio")
        .await?;
    assert_eq!(rows, [(1,)]);
    verify_connection(&mut conn).await?;
    Ok(())
}

#[compio::test]
async fn pipeline_stays_aborted_until_sync() -> Result<(), Error> {
    let mut conn = get_conn().await?;

    let (failed, skipped, aborted_before_sync, rows, aborted_after_sync) = conn
        .pipeline(async |p| {
            p.exec("SELECT 1/0", ())?;
            let failed = p.read_drop().await;
            p.exec("SELECT 1", ())?;
            let skipped = p.read_collect::<(i32,)>().await;
            let aborted_before_sync = p.is_aborted();
            p.sync().await?;
            p.exec("SELECT 2", ())?;
            let rows = p.read_collect::<(i32,)>().await?;
            Ok::<_, Error>((failed, skipped, aborted_before_sync, rows, p.is_aborted()))
        })
        .await?;

    assert!(
        matches!(&failed, Err(Error::Server(server)) if server.sqlstate_code() == "22012"),
        "{failed:?}"
    );
    assert!(
        matches!(skipped, Err(Error::PipelineAborted)),
        "{skipped:?}"
    );
    assert!(aborted_before_sync);
    assert_eq!(rows, [(2,)]);
    assert!(!aborted_after_sync);
    assert!(!conn.is_broken());
    verify_connection(&mut conn).await?;
    Ok(())
}

fn within<T: Send + 'static>(
    timeout: Duration,
    f: impl AsyncFnOnce() -> T + Send + 'static,
) -> Result<T, Error> {
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let _ = sender.send(compio::runtime::Runtime::new().map(|runtime| runtime.block_on(f())));
    });
    Ok(receiver
        .recv_timeout(timeout)
        .expect("did not finish within the timeout")?)
}

#[test]
fn pipeline_sync_with_results_larger_than_socket_buffers() -> Result<(), Error> {
    const STATEMENT_COUNT: usize = 100_000;
    const VALUE_LENGTH: usize = 1000;
    let expected = "x".repeat(VALUE_LENGTH);

    within(Duration::from_secs(60), async move || {
        let mut conn = get_conn().await?;
        let values = conn
            .pipeline(async |p| {
                for _ in 0..STATEMENT_COUNT {
                    p.exec("SELECT repeat('x', $1::int)", (VALUE_LENGTH as i32,))?;
                }
                p.sync().await?;
                let mut values = Vec::with_capacity(STATEMENT_COUNT);
                for _ in 0..STATEMENT_COUNT {
                    let rows: Vec<(String,)> = p.read_collect().await?;
                    values.push(rows);
                }
                Ok::<_, Error>(values)
            })
            .await?;

        assert_eq!(values.len(), STATEMENT_COUNT);
        for rows in &values {
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].0, expected);
        }
        verify_connection(&mut conn).await
    })?
}

#[test]
fn pipeline_sync_with_requests_larger_than_socket_buffers() -> Result<(), Error> {
    const STATEMENT_COUNT: usize = 200_000;
    const PAYLOAD_LENGTH: usize = 256;
    let payload: Vec<u8> = (0..PAYLOAD_LENGTH).map(|i| (i % 251) as u8).collect();

    within(Duration::from_secs(60), async move || {
        let mut conn = get_conn().await?;
        conn.query_drop(
            "CREATE TEMP TABLE _pipeline_large_request_test_compio (id int, payload bytea)",
        )
        .await?;

        conn.pipeline(async |p| {
            for id in 0..STATEMENT_COUNT {
                p.exec(
                    "INSERT INTO _pipeline_large_request_test_compio (id, payload) VALUES ($1, $2)",
                    (id as i32, &payload),
                )?;
            }
            p.sync().await?;
            for _ in 0..STATEMENT_COUNT {
                p.read_drop().await?;
            }
            Ok::<_, Error>(())
        })
        .await?;

        let rows: Vec<(i64, i64)> = conn
            .query_collect(
                "SELECT count(*), sum(length(payload)) FROM _pipeline_large_request_test_compio",
            )
            .await?;
        assert_eq!(
            rows,
            [(
                STATEMENT_COUNT as i64,
                (STATEMENT_COUNT * PAYLOAD_LENGTH) as i64
            )]
        );
        verify_connection(&mut conn).await
    })?
}
