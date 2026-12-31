//! Tests for the sync connection pool

#![cfg(feature = "sync")]
#![allow(clippy::panic_in_result_fn)]

mod session_state;

use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use session_state::{
    CHANGE_SESSION_STATE, DROP_SEQUENCE, LAST_SEQUENCE_VALUE_NOT_DEFINED,
    SELECT_LAST_SEQUENCE_VALUE, SELECT_SESSION_STATE, SessionState,
};
use zero_postgres::sync::Pool;
use zero_postgres::{AsyncMessage, Error, Opts, TypeRegistry};

const MAX_LIFETIME: Duration = Duration::from_secs(1);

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
fn get_times_out_waiting_for_permit() -> Result<(), Error> {
    const POOL_GET: Duration = Duration::from_millis(200);
    let mut opts = test_opts()?;
    opts.pool_max_concurrency = Some(1);
    opts.client_timeout.pool_get = Some(POOL_GET);
    let pool = Arc::new(Pool::new(opts)?);
    let held = pool.get()?;

    let started = Instant::now();
    let result = pool.get();
    assert!(matches!(result, Err(Error::Timeout)));
    assert!(started.elapsed() >= POOL_GET);

    drop(held);
    pool.get()?;
    Ok(())
}

#[test]
fn failed_connect_releases_permit() {
    let mut opts = test_opts().unwrap();
    opts.port = 1;
    opts.pool_max_concurrency = Some(1);
    opts.client_timeout.pool_get = Some(Duration::from_millis(200));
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
fn get_skips_conns_older_than_max_lifetime() -> Result<(), Error> {
    let mut opts = test_opts()?;
    opts.pool_max_lifetime = Some(MAX_LIFETIME);
    let pool = Arc::new(Pool::new(opts)?);
    let mut expired = Vec::new();
    for _ in 0..3 {
        expired.push(pool.get()?);
    }
    thread::sleep(MAX_LIFETIME);
    let fresh = pool.get()?;
    let fresh_id = fresh.backend_key().unwrap().process_id();

    drop(fresh);
    drop(expired);

    let conn = pool.get()?;
    assert_eq!(conn.backend_key().unwrap().process_id(), fresh_id);
    Ok(())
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

#[test]
fn check_in_resets_session_and_drops_conn_in_transaction() -> Result<(), Error> {
    let mut opts = test_opts()?;
    opts.pool_max_concurrency = Some(1);
    let pool = Arc::new(Pool::new(opts)?);

    let mut first = pool.get()?;
    let first_id = first.backend_key().unwrap().process_id();
    let initial_state: SessionState = first.query_collect(SELECT_SESSION_STATE)?;
    first.query_drop(CHANGE_SESSION_STATE)?;
    let changed_state: SessionState = first.query_collect(SELECT_SESSION_STATE)?;
    for (initial, changed) in initial_state.iter().zip(&changed_state) {
        assert_ne!(initial, changed);
    }
    drop(first);

    let mut second = pool.get()?;
    assert_eq!(second.backend_key().unwrap().process_id(), first_id);
    let reset_state: SessionState = second.query_collect(SELECT_SESSION_STATE)?;
    assert_eq!(reset_state, initial_state);
    let last_sequence_value = second.query_drop(SELECT_LAST_SEQUENCE_VALUE);
    assert_eq!(
        last_sequence_value.unwrap_err().sqlstate_code(),
        Some(LAST_SEQUENCE_VALUE_NOT_DEFINED)
    );
    second.query_drop(DROP_SEQUENCE)?;
    second.query_drop("BEGIN")?;
    drop(second);

    let third = pool.get()?;
    assert_ne!(third.backend_key().unwrap().process_id(), first_id);
    Ok(())
}

#[test]
fn check_in_resets_async_message_handler_and_type_registry() -> Result<(), Error> {
    let pool_registry = Arc::new(TypeRegistry::default());
    let mut opts = test_opts()?;
    opts.pool_max_concurrency = Some(1);
    opts.type_registry = Arc::clone(&pool_registry);
    let pool = Arc::new(Pool::new(opts)?);
    let received_messages = Arc::new(AtomicUsize::new(0));

    let mut first = pool.get()?;
    let first_id = first.backend_key().unwrap().process_id();
    let handler_messages = Arc::clone(&received_messages);
    first.set_async_message_handler(move |_: &AsyncMessage| {
        handler_messages.fetch_add(1, Ordering::SeqCst);
    });
    first.set_type_registry(Arc::new(TypeRegistry::default()));
    first.query_drop("SET application_name = 'first'")?;
    assert_eq!(received_messages.load(Ordering::SeqCst), 1);
    drop(first);

    let mut second = pool.get()?;
    assert_eq!(second.backend_key().unwrap().process_id(), first_id);
    assert!(std::ptr::eq(
        second.type_registry(),
        Arc::as_ptr(&pool_registry)
    ));
    second.query_drop("SET application_name = 'second'")?;
    assert_eq!(received_messages.load(Ordering::SeqCst), 1);
    Ok(())
}

// ─── Flaky Proxy ──────────────────────────────────────────────────────────────

const REJECTED_CONNECTIONS: usize = 3;

struct FlakyProxy {
    port: u16,
    accepted: Arc<AtomicUsize>,
}

impl FlakyProxy {
    fn spawn(upstream_host: String, upstream_port: u16) -> std::io::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let port = listener.local_addr()?.port();
        let accepted = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&accepted);
        thread::spawn(move || {
            for client in listener.incoming() {
                let Ok(client) = client else {
                    return;
                };
                if counter.fetch_add(1, Ordering::SeqCst) < REJECTED_CONNECTIONS {
                    continue;
                }
                let Ok(server) = TcpStream::connect((upstream_host.as_str(), upstream_port)) else {
                    return;
                };
                forward(client, server);
            }
        });
        Ok(Self { port, accepted })
    }

    fn accepted(&self) -> usize {
        self.accepted.load(Ordering::SeqCst)
    }
}

fn forward(client: TcpStream, server: TcpStream) {
    let (Ok(mut client_reader), Ok(mut server_reader)) = (client.try_clone(), server.try_clone())
    else {
        return;
    };
    let (mut client_writer, mut server_writer) = (client, server);
    thread::spawn(move || {
        let _ = std::io::copy(&mut client_reader, &mut server_writer);
        let _ = server_writer.shutdown(Shutdown::Write);
    });
    thread::spawn(move || {
        let _ = std::io::copy(&mut server_reader, &mut client_writer);
        let _ = client_writer.shutdown(Shutdown::Write);
    });
}

#[test]
fn get_retries_connect_until_success() {
    let mut opts = test_opts().unwrap();
    let proxy = FlakyProxy::spawn(opts.host.clone(), opts.port).unwrap();
    opts.host = "127.0.0.1".into();
    opts.port = proxy.port;
    let pool = Arc::new(Pool::new(opts).unwrap());

    let mut conn = pool.get().unwrap();
    conn.query_drop("SELECT 1").unwrap();
    assert_eq!(proxy.accepted(), REJECTED_CONNECTIONS + 1);
}

#[test]
fn get_returns_invalid_opts_immediately() {
    let mut opts = test_opts().unwrap();
    opts.host = String::new();
    opts.socket = None;
    let pool = Arc::new(Pool::new(opts).unwrap());
    let result = pool.get();
    assert!(
        matches!(&result.as_ref().err(), Some(Error::InvalidOpts(_))),
        "expected Error::InvalidOpts, got {:?}",
        result.err()
    );
}
