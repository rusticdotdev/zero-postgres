//! Integration tests for the Pipeline API.
//!
//! Tests the pipeline API that supports:
//! - Batching multiple queries without waiting for responses
//! - Reading results in order
//!
//! ## Test Matrix
//!
//! ### Basic Pipeline Tests
//! - `test_pipeline_exec` - Basic exec flow with raw SQL
//! - `test_pipeline_multiple_execs` - Multiple exec calls
//! - `test_pipeline_no_rows` - Query returning no rows
//! - `test_pipeline_multiple_rows` - Query returning multiple rows
//!
//! ### Prepared Statement Tests
//! - `test_pipeline_with_prepared` - Using prepared statements in pipeline
//!
//! ### Error Handling Tests
//! - `test_pipeline_sql_error` - SQL error propagation
//! - `test_pipeline_aborted_state` - Pipeline abort state after error
//!
//! ### INSERT/UPDATE/DELETE Tests
//! - `test_pipeline_insert` - INSERT in pipeline
//! - `test_pipeline_insert_returning` - INSERT with RETURNING clause
//!
//! ### Edge Cases
//! - `test_pipeline_empty` - Empty pipeline (just sync)
//! - `test_pipeline_pending_count` - Pending count tracking

#![allow(clippy::panic_in_result_fn, clippy::shadow_unrelated)]

use std::env;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;
use zero_postgres::ConnContext;
use zero_postgres::Error;
use zero_postgres::handler::ExtendedHandler;
#[cfg(feature = "lowlevel")]
use zero_postgres::protocol::backend::query::CommandComplete;
use zero_postgres::protocol::backend::query::{DataRow, RowDescription};
use zero_postgres::sync::Conn;

fn get_conn() -> Result<Conn, Error> {
    let db_url =
        env::var("DATABASE_URL").unwrap_or_else(|_| "postgres://localhost/postgres".to_string());
    // Disable TLS if not specified
    Conn::new(db_url.as_str())
}

/// Verify connection still works after pipeline operations
fn verify_connection(conn: &mut Conn) -> Result<(), Error> {
    let result: Vec<(i32,)> = conn.query_collect("SELECT 7919")?;
    assert_eq!(result[0].0, 7919);
    Ok(())
}

// === Basic Pipeline Tests ===

/// Test basic exec flow with raw SQL
#[test]
fn pipeline_exec() -> Result<(), Error> {
    let mut conn = get_conn()?;

    let result = conn.pipeline(|p| {
        p.exec("SELECT $1::int as num, $2::text as txt", (42, "hello"))?;
        p.sync();
        let rows: Vec<(i32, String)> = p.read_collect()?;
        Ok::<_, Error>(rows)
    })?;

    assert_eq!(result.len(), 1);
    assert_eq!(result[0], (42, "hello".to_string()));
    verify_connection(&mut conn)?;
    Ok(())
}

/// Test multiple exec calls
#[test]
fn pipeline_multiple_execs() -> Result<(), Error> {
    let mut conn = get_conn()?;

    let (r1, r2, r3) = conn.pipeline(|p| {
        p.exec("SELECT $1::int", (1,))?;
        p.exec("SELECT $1::int", (2,))?;
        p.exec("SELECT $1::int", (3,))?;

        p.sync();

        let r1: Vec<(i32,)> = p.read_collect()?;
        let r2: Vec<(i32,)> = p.read_collect()?;
        let r3: Vec<(i32,)> = p.read_collect()?;

        Ok::<_, Error>((r1, r2, r3))
    })?;

    assert_eq!(r1, vec![(1,)]);
    assert_eq!(r2, vec![(2,)]);
    assert_eq!(r3, vec![(3,)]);
    verify_connection(&mut conn)?;
    Ok(())
}

/// Test query that returns no rows
#[test]
fn pipeline_no_rows() -> Result<(), Error> {
    let mut conn = get_conn()?;

    let result: Vec<(i32,)> = conn.pipeline(|p| {
        p.exec("SELECT 1 WHERE false", ())?;
        p.sync();
        p.read_collect()
    })?;

    assert!(result.is_empty());
    verify_connection(&mut conn)?;
    Ok(())
}

/// Test query with multiple rows
#[test]
fn pipeline_multiple_rows() -> Result<(), Error> {
    let mut conn = get_conn()?;

    let result: Vec<(i32,)> = conn.pipeline(|p| {
        p.exec("SELECT * FROM (VALUES (1), (2), (3)) AS t(n)", ())?;
        p.sync();
        p.read_collect()
    })?;

    assert_eq!(result, vec![(1,), (2,), (3,)]);
    verify_connection(&mut conn)?;
    Ok(())
}

// === Prepared Statement Tests ===

/// Test using prepared statements in pipeline
#[test]
fn pipeline_with_prepared() -> Result<(), Error> {
    let mut conn = get_conn()?;

    // Prepare statement outside pipeline
    let stmt = conn.prepare("SELECT $1::int * 2")?;

    let (r1, r2) = conn.pipeline(|p| {
        p.exec(&stmt, (5,))?;
        p.exec(&stmt, (10,))?;

        p.sync();

        let r1: Vec<(i32,)> = p.read_collect()?;
        let r2: Vec<(i32,)> = p.read_collect()?;

        Ok::<_, Error>((r1, r2))
    })?;

    assert_eq!(r1, vec![(10,)]);
    assert_eq!(r2, vec![(20,)]);
    verify_connection(&mut conn)?;
    Ok(())
}

// === Error Handling Tests ===

#[test]
fn pipeline_read_without_queued_statement() -> Result<(), Error> {
    let mut conn = get_conn()?;

    let (before_exec, rows, after_read) = conn.pipeline(|p| {
        let before_exec = p.read_drop();
        p.exec("SELECT 1", ())?;
        let rows: Vec<(i32,)> = p.read_collect()?;
        let after_read = p.read_drop();
        Ok::<_, Error>((before_exec, rows, after_read))
    })?;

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
    verify_connection(&mut conn)?;
    Ok(())
}

/// Test SQL error propagation
#[test]
fn pipeline_sql_error() -> Result<(), Error> {
    let mut conn = get_conn()?;

    let result = conn.pipeline(|p| {
        p.exec("SELECT 1/0", ())?;

        p.sync();

        // Reading should fail with division by zero
        let result: Result<Vec<(i32,)>, _> = p.read_collect();
        assert!(result.is_err());
        let err = result.unwrap_err();
        assert!(
            err.to_string().contains("division by zero"),
            "Expected 'division by zero' error, got: {}",
            err
        );

        Ok::<_, Error>(())
    });

    result?;
    verify_connection(&mut conn)?;
    Ok(())
}

/// Test aborted pipeline state
#[test]
fn pipeline_aborted_state() -> Result<(), Error> {
    let mut conn = get_conn()?;

    let result = conn.pipeline(|p| {
        p.exec("SELECT 1", ())?;
        p.exec("SELECT 1/0", ())?; // This will fail
        p.exec("SELECT 2", ())?;

        p.sync();

        // First operation succeeds
        let r1: Vec<(i32,)> = p.read_collect()?;
        assert_eq!(r1, vec![(1,)]);

        // `SELECT 1/0` fails - pipeline becomes aborted
        let result: Result<Vec<(i32,)>, _> = p.read_collect();
        result.unwrap_err();

        // Subsequent reads should also fail due to aborted state
        let result3: Result<Vec<(i32,)>, _> = p.read_collect();
        assert!(result3.is_err());
        let err = result3.unwrap_err();
        assert!(
            err.to_string().contains("aborted"),
            "Expected 'aborted' error, got: {}",
            err
        );

        Ok::<_, Error>(())
    });

    result?;
    verify_connection(&mut conn)?;
    Ok(())
}

// === INSERT/UPDATE/DELETE Tests ===

/// Test INSERT in pipeline
#[test]
fn pipeline_insert() -> Result<(), Error> {
    let mut conn = get_conn()?;

    // Setup
    conn.query_drop("DROP TABLE IF EXISTS _pipeline_insert_test")?;
    conn.query_drop("CREATE TEMP TABLE _pipeline_insert_test (id int, name text)")?;

    conn.pipeline(|p| {
        p.exec(
            "INSERT INTO _pipeline_insert_test VALUES ($1, $2)",
            (1, "alice"),
        )?;
        p.exec(
            "INSERT INTO _pipeline_insert_test VALUES ($1, $2)",
            (2, "bob"),
        )?;

        p.sync();

        p.read_drop()?;
        p.read_drop()?;

        Ok::<_, Error>(())
    })?;

    // Verify inserts
    let rows: Vec<(i32, String)> =
        conn.query_collect("SELECT id, name FROM _pipeline_insert_test ORDER BY id")?;
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0], (1, "alice".to_string()));
    assert_eq!(rows[1], (2, "bob".to_string()));
    verify_connection(&mut conn)?;
    Ok(())
}

/// Test INSERT with RETURNING
#[test]
fn pipeline_insert_returning() -> Result<(), Error> {
    let mut conn = get_conn()?;

    // Setup
    conn.query_drop("DROP TABLE IF EXISTS _pipeline_returning_test")?;
    conn.query_drop(
        "CREATE TEMP TABLE _pipeline_returning_test (id serial PRIMARY KEY, name text)",
    )?;

    let (r1, r2) = conn.pipeline(|p| {
        p.exec(
            "INSERT INTO _pipeline_returning_test (name) VALUES ($1) RETURNING id",
            ("alice",),
        )?;
        p.exec(
            "INSERT INTO _pipeline_returning_test (name) VALUES ($1) RETURNING id",
            ("bob",),
        )?;

        p.sync();

        let r1: Vec<(i32,)> = p.read_collect()?;
        let r2: Vec<(i32,)> = p.read_collect()?;

        Ok::<_, Error>((r1, r2))
    })?;

    assert_eq!(r1.len(), 1);
    assert_eq!(r2.len(), 1);
    assert!(r1[0].0 < r2[0].0, "IDs should be sequential");
    verify_connection(&mut conn)?;
    Ok(())
}

// === Edge Cases ===

/// Test empty pipeline (just sync)
#[test]
fn pipeline_empty() -> Result<(), Error> {
    let mut conn = get_conn()?;

    conn.pipeline(|p| {
        p.sync();
        Ok::<_, Error>(())
    })?;
    // Should complete without error
    verify_connection(&mut conn)?;
    Ok(())
}

/// Test pending_count tracking
#[test]
fn pipeline_pending_count() -> Result<(), Error> {
    let mut conn = get_conn()?;

    conn.pipeline(|p| {
        assert_eq!(p.pending_count(), 0);

        p.exec("SELECT 1", ())?;
        assert_eq!(p.pending_count(), 1);

        p.exec("SELECT 2", ())?;
        assert_eq!(p.pending_count(), 2);

        p.sync();

        let _: Vec<(i32,)> = p.read_collect()?;
        assert_eq!(p.pending_count(), 1);

        let _: Vec<(i32,)> = p.read_collect()?;
        assert_eq!(p.pending_count(), 0);

        Ok::<_, Error>(())
    })?;
    verify_connection(&mut conn)?;
    Ok(())
}

/// Test read_first for single row result
#[test]
fn pipeline_read_first() -> Result<(), Error> {
    let mut conn = get_conn()?;

    let result = conn.pipeline(|p| {
        p.exec("SELECT 42::int", ())?;
        p.sync();
        p.read_first::<(i32,)>()
    })?;

    assert_eq!(result, Some((42,)));
    verify_connection(&mut conn)?;
    Ok(())
}

/// Test read_first returns None for empty result
#[test]
fn pipeline_read_first_empty() -> Result<(), Error> {
    let mut conn = get_conn()?;

    let result = conn.pipeline(|p| {
        p.exec("SELECT 1 WHERE false", ())?;
        p.sync();
        p.read_first::<(i32,)>()
    })?;

    assert_eq!(result, None);
    verify_connection(&mut conn)?;
    Ok(())
}

// === Auto-Flush Tests ===

/// Test basic auto-flush: read without explicit flush()
#[test]
fn pipeline_auto_flush_basic() -> Result<(), Error> {
    let mut conn = get_conn()?;

    let (r1, r2) = conn.pipeline(|p| {
        p.exec("SELECT $1::int", (1,))?;
        p.exec("SELECT $1::int", (2,))?;
        // No explicit flush() - read should auto-flush
        let r1: Vec<(i32,)> = p.read_collect()?;
        let r2: Vec<(i32,)> = p.read_collect()?;
        Ok::<_, Error>((r1, r2))
    })?;

    assert_eq!(r1, vec![(1,)]);
    assert_eq!(r2, vec![(2,)]);
    verify_connection(&mut conn)?;
    Ok(())
}

/// Test interleaved exec/read pattern without explicit sync
/// exec()*n, read some, exec() more, read remaining
#[test]
fn pipeline_interleaved_exec_read() -> Result<(), Error> {
    let mut conn = get_conn()?;

    let (r1, r2, r3, r4) = conn.pipeline(|p| {
        // First batch of execs
        p.exec("SELECT $1::int", (1,))?;
        p.exec("SELECT $1::int", (2,))?;

        // Read first two (auto-flushes)
        let r1: Vec<(i32,)> = p.read_collect()?;
        let r2: Vec<(i32,)> = p.read_collect()?;

        // Second batch of execs
        p.exec("SELECT $1::int", (3,))?;
        p.exec("SELECT $1::int", (4,))?;

        // Read remaining (auto-flushes again)
        let r3: Vec<(i32,)> = p.read_collect()?;
        let r4: Vec<(i32,)> = p.read_collect()?;

        Ok::<_, Error>((r1, r2, r3, r4))
    })?;

    assert_eq!(r1, vec![(1,)]);
    assert_eq!(r2, vec![(2,)]);
    assert_eq!(r3, vec![(3,)]);
    assert_eq!(r4, vec![(4,)]);
    verify_connection(&mut conn)?;
    Ok(())
}

/// Test partial reads then more execs before reading rest
#[test]
fn pipeline_partial_read_then_exec() -> Result<(), Error> {
    let mut conn = get_conn()?;

    let (r1, r2, r3, r4, r5) = conn.pipeline(|p| {
        // Queue 3 operations
        p.exec("SELECT $1::int", (1,))?;
        p.exec("SELECT $1::int", (2,))?;
        p.exec("SELECT $1::int", (3,))?;

        // Read only first one (auto-flushes all 3)
        let r1: Vec<(i32,)> = p.read_collect()?;

        // Queue more operations before reading r2, r3
        p.exec("SELECT $1::int", (4,))?;
        p.exec("SELECT $1::int", (5,))?;

        // Read r2 (no flush needed, was flushed with r1)
        let r2: Vec<(i32,)> = p.read_collect()?;

        // Read r3 - this should trigger flush for r4, r5
        let r3: Vec<(i32,)> = p.read_collect()?;

        // Read remaining
        let r4: Vec<(i32,)> = p.read_collect()?;
        let r5: Vec<(i32,)> = p.read_collect()?;

        Ok::<_, Error>((r1, r2, r3, r4, r5))
    })?;

    assert_eq!(r1, vec![(1,)]);
    assert_eq!(r2, vec![(2,)]);
    assert_eq!(r3, vec![(3,)]);
    assert_eq!(r4, vec![(4,)]);
    assert_eq!(r5, vec![(5,)]);
    verify_connection(&mut conn)?;
    Ok(())
}

/// Test multiple exec/read batches with error in between
#[test]
fn pipeline_multiple_batches_with_error() -> Result<(), Error> {
    let mut conn = get_conn()?;

    let result = conn.pipeline(|p| {
        // First batch - all succeed
        p.exec("SELECT $1::int", (1,))?;
        p.exec("SELECT $1::int", (2,))?;

        let r1: Vec<(i32,)> = p.read_collect()?;
        let r2: Vec<(i32,)> = p.read_collect()?;

        assert_eq!(r1, vec![(1,)]);
        assert_eq!(r2, vec![(2,)]);

        // Second batch - has an error
        p.exec("SELECT $1::int", (3,))?;
        p.exec("SELECT 1/0", ())?; // Error
        p.exec("SELECT $1::int", (5,))?;

        let r3: Vec<(i32,)> = p.read_collect()?;
        assert_eq!(r3, vec![(3,)]);

        // result4 fails
        let result4: Result<Vec<(i32,)>, _> = p.read_collect();
        result4.unwrap_err();

        // result5 should fail due to aborted state
        let result5: Result<Vec<(i32,)>, _> = p.read_collect();
        assert!(result5.is_err());
        assert!(result5.unwrap_err().to_string().contains("aborted"));

        Ok::<_, Error>(())
    });

    // Pipeline should recover after error via cleanup
    result?;
    verify_connection(&mut conn)?;
    Ok(())
}

/// Test recovery after error - can start new batch
#[test]
fn pipeline_error_recovery_new_batch() -> Result<(), Error> {
    let mut conn = get_conn()?;

    // First pipeline with error
    let _ = conn.pipeline(|p| {
        p.exec("SELECT 1/0", ())?;
        let _: Result<Vec<(i32,)>, _> = p.read_collect();
        Ok::<_, Error>(())
    });

    // Second pipeline should work fine
    let result = conn.pipeline(|p| {
        p.exec("SELECT $1::int", (100,))?;
        let r1: Vec<(i32,)> = p.read_collect()?;
        Ok::<_, Error>(r1)
    })?;

    assert_eq!(result, vec![(100,)]);
    verify_connection(&mut conn)?;
    Ok(())
}

/// Test explicit flush then read (no auto-flush)
#[test]
fn pipeline_explicit_flush() -> Result<(), Error> {
    let mut conn = get_conn()?;

    let (r1, r2) = conn.pipeline(|p| {
        p.exec("SELECT $1::int", (1,))?;
        p.exec("SELECT $1::int", (2,))?;

        // Explicit flush - sends FLUSH not SYNC
        p.flush();

        // Reads don't auto-flush (buffer is empty)
        let r1: Vec<(i32,)> = p.read_collect()?;
        let r2: Vec<(i32,)> = p.read_collect()?;

        // Cleanup will send SYNC on exit
        Ok::<_, Error>((r1, r2))
    })?;

    assert_eq!(r1, vec![(1,)]);
    assert_eq!(r2, vec![(2,)]);
    verify_connection(&mut conn)?;
    Ok(())
}

/// Test complex interleaving: exec, read, exec, read, exec, read
#[test]
fn pipeline_complex_interleave() -> Result<(), Error> {
    let mut conn = get_conn()?;

    let results = conn.pipeline(|p| {
        let mut results = Vec::new();

        for i in 1..=5 {
            p.exec("SELECT $1::int", (i,))?;
            let r: Vec<(i32,)> = p.read_collect()?;
            results.push(r[0].0);
        }

        Ok::<_, Error>(results)
    })?;

    assert_eq!(results, vec![1, 2, 3, 4, 5]);
    verify_connection(&mut conn)?;
    Ok(())
}

/// Test pipeline continues after error batch with new batch
/// Batch 1: error -> read all (some fail)
/// Batch 2: should work normally
#[test]
fn pipeline_continue_after_error_batch() -> Result<(), Error> {
    let mut conn = get_conn()?;

    let (r1, r4, r5) = conn.pipeline(|p| {
        // First batch - has an error in the middle
        p.exec("SELECT $1::int", (1,))?;
        p.exec("SELECT 1/0", ())?; // Error
        p.exec("SELECT $1::int", (3,))?;

        // Read first batch
        let r1: Vec<(i32,)> = p.read_collect()?;
        assert_eq!(r1, vec![(1,)]);

        // result2 fails
        let result2: Result<Vec<(i32,)>, _> = p.read_collect();
        result2.unwrap_err();

        // result3 fails due to aborted
        let result3: Result<Vec<(i32,)>, _> = p.read_collect();
        result3.unwrap_err();

        p.sync();
        p.exec("SELECT $1::int", (4,))?;
        p.exec("SELECT $1::int", (5,))?;

        let r4: Vec<(i32,)> = p.read_collect()?;
        let r5: Vec<(i32,)> = p.read_collect()?;

        Ok::<_, Error>((r1, r4, r5))
    })?;

    assert_eq!(r1, vec![(1,)]);
    assert_eq!(r4, vec![(4,)]);
    assert_eq!(r5, vec![(5,)]);
    verify_connection(&mut conn)?;
    Ok(())
}

#[test]
fn pipeline_terminated_backend_returns_server_fatal_error() -> Result<(), Error> {
    let mut conn = get_conn()?;

    let result = conn.pipeline(|p| {
        p.exec("SELECT pg_terminate_backend(pg_backend_pid())", ())?;
        p.read_drop()
    });

    assert!(
        matches!(&result, Err(Error::Server(server)) if server.sqlstate_code() == "57P01"),
        "{result:?}"
    );
    assert!(conn.is_broken());
    Ok(())
}

struct PanicHandler;

impl ExtendedHandler for PanicHandler {
    type Error = Error;

    #[expect(clippy::panic)]
    fn row(
        &mut self,
        _cols: RowDescription<'_>,
        _row: DataRow<'_>,
        _context: &ConnContext,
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
        _context: &ConnContext,
    ) -> Result<(), Error> {
        self.row += 1;
        Ok(())
    }

    fn result_end(&mut self, _complete: CommandComplete<'_>) -> Result<(), Error> {
        self.result_end += 1;
        Ok(())
    }
}

fn within<T: Send + 'static>(timeout: Duration, f: impl FnOnce() -> T + Send + 'static) -> T {
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let _ = sender.send(f());
    });
    receiver
        .recv_timeout(timeout)
        .expect("did not finish within the timeout")
}

#[test]
fn pipeline_on_broken_connection_returns_connection_broken() -> Result<(), Error> {
    let mut conn = get_conn()?;

    let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        conn.exec("SELECT generate_series(1, 3)", (), &mut PanicHandler)
    }));
    panicked.unwrap_err();
    assert!(conn.is_broken());

    let result = conn.pipeline(|p| {
        p.exec("SELECT 1", ())?;
        p.sync();
        p.read_collect::<(i32,)>()
    });

    assert!(matches!(result, Err(Error::ConnectionBroken)), "{result:?}");
    assert!(conn.is_broken());
    let next = conn.query_drop("SELECT 1");
    assert!(matches!(next, Err(Error::ConnectionBroken)), "{next:?}");
    Ok(())
}

#[cfg(feature = "lowlevel")]
#[test]
fn pipeline_read_handler_panic_marks_connection_broken() -> Result<(), Error> {
    let mut conn = get_conn()?;

    let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        conn.pipeline(|p| {
            p.exec("SELECT generate_series(1, 3)", ())?;
            p.flush();
            p.read(&mut PanicHandler)
        })
    }));

    panicked.unwrap_err();
    assert!(conn.is_broken());
    let next = conn.query_collect::<(i32,)>("SELECT 1");
    assert!(matches!(next, Err(Error::ConnectionBroken)), "{next:?}");
    let pipeline = conn.pipeline(|p| {
        p.exec("SELECT 1", ())?;
        p.read_drop()
    });
    assert!(
        matches!(pipeline, Err(Error::ConnectionBroken)),
        "{pipeline:?}"
    );
    Ok(())
}

#[test]
fn pipeline_cleanup_sends_sync_for_flushed_statements() -> Result<(), Error> {
    let mut conn = get_conn()?;
    conn.query_drop("CREATE TEMP TABLE _pipeline_cleanup_sync_test (id int)")?;

    conn.pipeline(|p| {
        p.exec("SELECT 1", ())?;
        p.sync();
        p.exec("INSERT INTO _pipeline_cleanup_sync_test VALUES (1)", ())?;
        p.flush();
        Ok::<_, Error>(())
    })?;

    assert!(!conn.is_broken());
    let failing = conn.query_drop("SELECT 1/0");
    assert!(
        matches!(&failing, Err(Error::Server(server)) if server.sqlstate_code() == "22012"),
        "{failing:?}"
    );
    let rows: Vec<(i32,)> = conn.query_collect("SELECT id FROM _pipeline_cleanup_sync_test")?;
    assert_eq!(rows, [(1,)]);
    verify_connection(&mut conn)?;
    Ok(())
}

#[test]
fn pipeline_cleanup_after_unread_failed_statement_with_sync() -> Result<(), Error> {
    let mut conn = get_conn()?;

    let (mut conn, result) = within(Duration::from_secs(5), move || {
        let result = conn.pipeline(|p| {
            p.exec("SELECT 1/0", ())?;
            p.exec("SELECT 2", ())?;
            p.sync();
            Ok::<_, Error>(())
        });
        (conn, result)
    });

    assert!(
        matches!(&result, Err(Error::Server(server)) if server.sqlstate_code() == "22012"),
        "{result:?}"
    );
    assert!(!conn.is_broken());
    let rows: Vec<(i32,)> = conn.exec_collect("SELECT $1::int", (3_i32,))?;
    assert_eq!(rows, [(3,)]);
    verify_connection(&mut conn)?;
    Ok(())
}

#[test]
fn pipeline_cleanup_after_unread_failed_statement_without_sync() -> Result<(), Error> {
    let mut conn = get_conn()?;

    let (mut conn, result) = within(Duration::from_secs(5), move || {
        let result = conn.pipeline(|p| {
            p.exec("SELECT 1/0", ())?;
            p.exec("SELECT 2", ())?;
            Ok::<_, Error>(())
        });
        (conn, result)
    });

    assert!(
        matches!(&result, Err(Error::Server(server)) if server.sqlstate_code() == "22012"),
        "{result:?}"
    );
    assert!(!conn.is_broken());
    let rows: Vec<(i32,)> = conn.exec_collect("SELECT $1::int", (3_i32,))?;
    assert_eq!(rows, [(3,)]);
    verify_connection(&mut conn)?;
    Ok(())
}

#[test]
fn pipeline_sync_before_any_statement() -> Result<(), Error> {
    let mut conn = get_conn()?;

    let rows = conn.pipeline(|p| {
        p.sync();
        p.exec("SELECT 5", ())?;
        p.read_collect::<(i32,)>()
    })?;

    assert_eq!(rows, [(5,)]);
    assert!(!conn.is_broken());
    let rows = conn.pipeline(|p| {
        p.sync();
        p.sync();
        p.exec("SELECT 6", ())?;
        p.sync();
        p.read_collect::<(i32,)>()
    })?;
    assert_eq!(rows, [(6,)]);
    verify_connection(&mut conn)?;
    Ok(())
}

#[test]
fn pipeline_failed_statement_read_after_flush() -> Result<(), Error> {
    let mut conn = get_conn()?;

    let (mut conn, result) = within(Duration::from_secs(5), move || {
        let result = conn.pipeline(|p| {
            p.exec("SELECT 1/0", ())?;
            p.flush();
            let failed = p.read_drop();
            let aborted_after_error = p.is_aborted();
            p.sync();
            p.exec("SELECT 6", ())?;
            let rows = p.read_collect::<(i32,)>()?;
            Ok::<_, Error>((failed, aborted_after_error, rows, p.is_aborted()))
        });
        (conn, result)
    });
    let (failed, aborted_after_error, rows, aborted_after_sync) = result?;

    assert!(
        matches!(&failed, Err(Error::Server(server)) if server.sqlstate_code() == "22012"),
        "{failed:?}"
    );
    assert!(aborted_after_error);
    assert_eq!(rows, [(6,)]);
    assert!(!aborted_after_sync);
    assert!(!conn.is_broken());
    verify_connection(&mut conn)?;
    Ok(())
}

#[cfg(feature = "lowlevel")]
#[test]
fn pipeline_read_calls_result_start_like_exec() -> Result<(), Error> {
    let mut conn = get_conn()?;
    conn.query_drop("CREATE TEMP TABLE _pipeline_result_start_test (id int)")?;
    let select = conn.prepare("SELECT generate_series(1, $1)")?;
    let insert = conn.prepare("INSERT INTO _pipeline_result_start_test VALUES ($1)")?;

    let mut exec_select = CallCounts::default();
    conn.exec("SELECT generate_series(1, 2)", (), &mut exec_select)?;
    let mut exec_insert = CallCounts::default();
    conn.exec(
        "INSERT INTO _pipeline_result_start_test VALUES (1)",
        (),
        &mut exec_insert,
    )?;

    let counts = conn.pipeline(|p| {
        p.exec("SELECT generate_series(1, 2)", ())?;
        p.exec(&select, (2_i32,))?;
        p.exec("INSERT INTO _pipeline_result_start_test VALUES (2)", ())?;
        p.exec(&insert, (3_i32,))?;
        p.sync();
        let mut counts: [CallCounts; 4] = Default::default();
        for count in &mut counts {
            p.read(count)?;
        }
        Ok::<_, Error>(counts)
    })?;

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
    verify_connection(&mut conn)?;
    Ok(())
}

#[test]
#[expect(clippy::panic)]
fn pipeline_unfinished_closure_marks_connection_broken() -> Result<(), Error> {
    let mut conn = get_conn()?;

    let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        conn.pipeline(|p| -> Result<(), Error> {
            p.exec("SELECT 1", ())?;
            p.flush();
            p.read_drop()?;
            std::panic::panic_any("closure panic")
        })
    }));

    panicked.unwrap_err();
    assert!(conn.is_broken());
    let next = conn.query_drop("SELECT 1");
    assert!(matches!(next, Err(Error::ConnectionBroken)), "{next:?}");
    Ok(())
}

#[test]
fn pipeline_read_does_not_commit() -> Result<(), Error> {
    let mut conn = get_conn()?;
    conn.query_drop("CREATE TEMP TABLE _pipeline_read_commit_test (id int)")?;

    let failed = conn.pipeline(|p| {
        p.exec("INSERT INTO _pipeline_read_commit_test VALUES (1)", ())?;
        p.read_drop()?;
        p.exec("SELECT 1/0", ())?;
        Ok::<_, Error>(p.read_drop())
    })?;

    assert!(
        matches!(&failed, Err(Error::Server(server)) if server.sqlstate_code() == "22012"),
        "{failed:?}"
    );
    assert!(!conn.is_broken());
    let rows: Vec<(i32,)> = conn.query_collect("SELECT id FROM _pipeline_read_commit_test")?;
    assert_eq!(rows, []);
    verify_connection(&mut conn)?;
    Ok(())
}

#[test]
fn pipeline_sync_commits_before_later_failure() -> Result<(), Error> {
    let mut conn = get_conn()?;
    conn.query_drop("CREATE TEMP TABLE _pipeline_sync_commit_test (id int)")?;

    let failed = conn.pipeline(|p| {
        p.exec("INSERT INTO _pipeline_sync_commit_test VALUES (1)", ())?;
        p.read_drop()?;
        p.sync();
        p.exec("SELECT 1/0", ())?;
        Ok::<_, Error>(p.read_drop())
    })?;

    assert!(
        matches!(&failed, Err(Error::Server(server)) if server.sqlstate_code() == "22012"),
        "{failed:?}"
    );
    assert!(!conn.is_broken());
    let rows: Vec<(i32,)> = conn.query_collect("SELECT id FROM _pipeline_sync_commit_test")?;
    assert_eq!(rows, [(1,)]);
    verify_connection(&mut conn)?;
    Ok(())
}

#[test]
fn pipeline_stays_aborted_until_sync() -> Result<(), Error> {
    let mut conn = get_conn()?;

    let (failed, skipped, aborted_before_sync, rows, aborted_after_sync) = conn.pipeline(|p| {
        p.exec("SELECT 1/0", ())?;
        let failed = p.read_drop();
        p.exec("SELECT 1", ())?;
        let skipped = p.read_collect::<(i32,)>();
        let aborted_before_sync = p.is_aborted();
        p.sync();
        p.exec("SELECT 2", ())?;
        let rows = p.read_collect::<(i32,)>()?;
        Ok::<_, Error>((failed, skipped, aborted_before_sync, rows, p.is_aborted()))
    })?;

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
    verify_connection(&mut conn)?;
    Ok(())
}

#[test]
fn string_statement_is_accepted_by_exec_and_pipeline() -> Result<(), Error> {
    let mut conn = get_conn()?;
    let sql = String::from("SELECT $1::int");

    let by_reference: Vec<(i32,)> = conn.exec_collect(&sql, (1_i32,))?;
    let (outside_pipeline, inside_pipeline) = conn.pipeline(|p| {
        p.exec(&sql, (2_i32,))?;
        let built_in_closure = format!("SELECT {}", 4);
        p.exec(built_in_closure, ())?;
        Ok::<_, Error>((p.read_collect::<(i32,)>()?, p.read_collect::<(i32,)>()?))
    })?;
    let by_value: Vec<(i32,)> = conn.exec_collect(sql, (3_i32,))?;

    assert_eq!(by_reference, vec![(1,)]);
    assert_eq!(outside_pipeline, vec![(2,)]);
    assert_eq!(inside_pipeline, vec![(4,)]);
    assert_eq!(by_value, vec![(3,)]);
    Ok(())
}

#[test]
fn pipeline_sync_with_results_larger_than_socket_buffers() -> Result<(), Error> {
    const STATEMENT_COUNT: usize = 100_000;
    const VALUE_LENGTH: usize = 1000;
    let mut conn = get_conn()?;
    let expected = "x".repeat(VALUE_LENGTH);

    let (mut conn, values) = within(Duration::from_secs(60), move || {
        let values = conn.pipeline(|p| {
            for _ in 0..STATEMENT_COUNT {
                p.exec("SELECT repeat('x', $1::int)", (VALUE_LENGTH as i32,))?;
            }
            p.sync();
            let mut values = Vec::with_capacity(STATEMENT_COUNT);
            for _ in 0..STATEMENT_COUNT {
                let rows: Vec<(String,)> = p.read_collect()?;
                values.push(rows);
            }
            Ok::<_, Error>(values)
        });
        (conn, values)
    });
    let values = values?;

    assert_eq!(values.len(), STATEMENT_COUNT);
    for rows in &values {
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].0, expected);
    }
    verify_connection(&mut conn)?;
    Ok(())
}

#[test]
fn pipeline_sync_with_requests_larger_than_socket_buffers() -> Result<(), Error> {
    const STATEMENT_COUNT: usize = 200_000;
    const PAYLOAD_LENGTH: usize = 256;
    let mut conn = get_conn()?;
    conn.query_drop("CREATE TEMP TABLE _pipeline_large_request_test (id int, payload bytea)")?;
    let payload: Vec<u8> = (0..PAYLOAD_LENGTH).map(|i| (i % 251) as u8).collect();

    let (mut conn, result) = within(Duration::from_secs(60), move || {
        let result = conn.pipeline(|p| {
            for id in 0..STATEMENT_COUNT {
                p.exec(
                    "INSERT INTO _pipeline_large_request_test (id, payload) VALUES ($1, $2)",
                    (id as i32, &payload),
                )?;
            }
            p.sync();
            for _ in 0..STATEMENT_COUNT {
                p.read_drop()?;
            }
            Ok::<_, Error>(())
        });
        (conn, result)
    });
    result?;

    let rows: Vec<(i64, i64)> = conn
        .query_collect("SELECT count(*), sum(length(payload)) FROM _pipeline_large_request_test")?;
    assert_eq!(
        rows,
        [(
            STATEMENT_COUNT as i64,
            (STATEMENT_COUNT * PAYLOAD_LENGTH) as i64
        )]
    );
    verify_connection(&mut conn)?;
    Ok(())
}
