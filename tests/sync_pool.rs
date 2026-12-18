//! Tests for the sync connection pool

#![cfg(feature = "sync")]
#![allow(clippy::panic_in_result_fn)]

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;

use zero_postgres::sync::Pool;
use zero_postgres::{Error, Opts};

fn test_opts() -> Result<Opts, Error> {
    let db_url = std::env::var("DATABASE_URL")
        .unwrap_or_else(|_| "postgres://localhost/postgres".to_string());
    Opts::try_from(db_url.as_str())
}

#[test]
fn max_concurrency_limits_checked_out_conns() {
    let mut opts = test_opts().unwrap();
    opts.pool_max_concurrency = Some(2);
    let pool = Arc::new(Pool::new(opts).unwrap());
    let active = AtomicUsize::new(0);
    thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| {
                for _ in 0..20 {
                    let mut conn = pool.get().unwrap();
                    let now_active = active.fetch_add(1, Ordering::SeqCst) + 1;
                    assert!(now_active <= 2, "{now_active} connections checked out");
                    conn.query_drop("SELECT 1").unwrap();
                    active.fetch_sub(1, Ordering::SeqCst);
                }
            });
        }
    });
}

#[test]
fn failed_connect_releases_permit() {
    let mut opts = test_opts().unwrap();
    opts.port = 1;
    opts.pool_max_concurrency = Some(1);
    let pool = Arc::new(Pool::new(opts).unwrap());
    // With a leaked permit, the second call would block forever.
    assert!(pool.get().is_err());
    assert!(pool.get().is_err());
}

#[test]
fn zero_max_concurrency_is_rejected() {
    let mut opts = test_opts().unwrap();
    opts.pool_max_concurrency = Some(0);
    assert!(matches!(Pool::new(opts), Err(Error::InvalidOpts(_))));
}

#[test]
fn get_replaces_terminated_idle_conns() -> Result<(), Error> {
    let pool = Arc::new(Pool::new(test_opts()?)?);
    let mut checked_out = Vec::new();
    let mut backend_ids = Vec::new();
    for _ in 0..3 {
        let mut conn = pool.get()?;
        let backend_id: Option<(i32,)> = conn.query_first("SELECT pg_backend_pid()")?;
        backend_ids.extend(backend_id);
        checked_out.push(conn);
    }
    drop(checked_out);

    let mut killer = zero_postgres::sync::Conn::new(test_opts()?)?;
    for backend_id in &backend_ids {
        killer.exec_drop("SELECT pg_terminate_backend($1, 5000)", backend_id)?;
    }

    for _ in 0..2 {
        let mut conn = pool.get()?;
        let row: Option<(i32,)> = conn.query_first("SELECT pg_backend_pid()")?;
        assert!(row.is_some_and(|row| !backend_ids.contains(&row)));
    }
    Ok(())
}
