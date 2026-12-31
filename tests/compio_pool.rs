//! Tests for the compio connection pool

#![cfg(feature = "compio")]
#![allow(clippy::panic_in_result_fn)]

mod session_state;

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use session_state::{
    CHANGE_SESSION_STATE, DROP_SEQUENCE, LAST_SEQUENCE_VALUE_NOT_DEFINED,
    SELECT_LAST_SEQUENCE_VALUE, SELECT_SESSION_STATE, SessionState,
};
use zero_postgres::compio::Pool;
use zero_postgres::{AsyncMessage, Error, Opts, TypeRegistry};

const MAX_LIFETIME: Duration = Duration::from_secs(1);
const CHECK_IN_WAIT: Duration = Duration::from_millis(200);

fn test_opts() -> Result<Opts, Error> {
    let db_url = std::env::var("DATABASE_URL")
        .unwrap_or_else(|_| "postgres://localhost/postgres".to_string());
    Opts::try_from(db_url.as_str())
}

#[compio::test]
async fn pool_max_concurrency() -> Result<(), Error> {
    let mut opts = test_opts()?;
    opts.pool_max_concurrency = Some(1);
    let pool = Pool::new(opts)?;

    let mut first = pool.get().await?;
    let acquired = Rc::new(Cell::new(false));
    let waiter = compio::runtime::spawn({
        let pool = Rc::clone(&pool);
        let acquired = Rc::clone(&acquired);
        async move {
            let conn = pool.get().await;
            acquired.set(true);
            conn.map(drop)
        }
    });

    // Give the waiter a chance to run while `first` is checked out.
    first.query_drop("SELECT pg_sleep(0.1)").await?;
    assert!(!acquired.get(), "second get() must wait for the permit");

    drop(first);
    waiter.await.expect("waiter task panicked")?;
    assert!(acquired.get());
    Ok(())
}

#[test]
fn pool_drop_outside_runtime() -> Result<(), Error> {
    let runtime = compio::runtime::Runtime::new()?;
    let pool = Pool::new(test_opts()?)?;
    let conn = runtime.block_on(pool.get())?;
    // Must not panic even though no runtime is current here.
    drop(conn);
    Ok(())
}

#[test]
fn zero_max_concurrency_is_rejected() -> Result<(), Error> {
    let mut opts = test_opts()?;
    opts.pool_max_concurrency = Some(0);
    assert!(matches!(Pool::new(opts), Err(Error::InvalidOpts(_))));
    Ok(())
}

#[compio::test]
async fn get_skips_conns_older_than_max_lifetime() -> Result<(), Error> {
    let mut opts = test_opts()?;
    opts.pool_max_lifetime = Some(MAX_LIFETIME);
    let pool = Pool::new(opts)?;
    let mut expired = Vec::new();
    for _ in 0..3 {
        expired.push(pool.get().await?);
    }
    compio::time::sleep(MAX_LIFETIME).await;
    let fresh = pool.get().await?;
    let fresh_id = fresh.backend_key().unwrap().process_id();

    drop(fresh);
    compio::time::sleep(CHECK_IN_WAIT).await;
    drop(expired);
    compio::time::sleep(CHECK_IN_WAIT).await;

    let conn = pool.get().await?;
    assert_eq!(conn.backend_key().unwrap().process_id(), fresh_id);
    Ok(())
}

#[compio::test]
async fn get_replaces_terminated_idle_conns() -> Result<(), Error> {
    let pool = Pool::new(test_opts()?)?;
    let mut checked_out = Vec::new();
    let mut backend_ids = Vec::new();
    for _ in 0..3 {
        let mut conn = pool.get().await?;
        let backend_id: Option<(i32,)> = conn.query_first("SELECT pg_backend_pid()").await?;
        backend_ids.extend(backend_id);
        checked_out.push(conn);
    }
    drop(checked_out);
    compio::time::sleep(std::time::Duration::from_millis(200)).await;

    let mut killer = zero_postgres::compio::Conn::new(test_opts()?).await?;
    for backend_id in &backend_ids {
        killer
            .exec_drop("SELECT pg_terminate_backend($1, 5000)", backend_id)
            .await?;
    }

    for _ in 0..2 {
        let mut conn = pool.get().await?;
        let row: Option<(i32,)> = conn.query_first("SELECT pg_backend_pid()").await?;
        assert!(row.is_some_and(|row| !backend_ids.contains(&row)));
    }
    Ok(())
}

#[compio::test]
async fn check_in_resets_session_and_drops_conn_in_transaction() -> Result<(), Error> {
    let mut opts = test_opts()?;
    opts.pool_max_concurrency = Some(1);
    let pool = Pool::new(opts)?;

    let mut first = pool.get().await?;
    let first_id = first.backend_key().unwrap().process_id();
    let initial_state: SessionState = first.query_collect(SELECT_SESSION_STATE).await?;
    first.query_drop(CHANGE_SESSION_STATE).await?;
    let changed_state: SessionState = first.query_collect(SELECT_SESSION_STATE).await?;
    for (initial, changed) in initial_state.iter().zip(&changed_state) {
        assert_ne!(initial, changed);
    }
    drop(first);

    let mut second = pool.get().await?;
    assert_eq!(second.backend_key().unwrap().process_id(), first_id);
    let reset_state: SessionState = second.query_collect(SELECT_SESSION_STATE).await?;
    assert_eq!(reset_state, initial_state);
    let last_sequence_value = second.query_drop(SELECT_LAST_SEQUENCE_VALUE).await;
    assert_eq!(
        last_sequence_value.unwrap_err().sqlstate_code(),
        Some(LAST_SEQUENCE_VALUE_NOT_DEFINED)
    );
    second.query_drop(DROP_SEQUENCE).await?;
    second.query_drop("BEGIN").await?;
    drop(second);

    let third = pool.get().await?;
    assert_ne!(third.backend_key().unwrap().process_id(), first_id);
    Ok(())
}

#[compio::test]
async fn check_in_resets_async_message_handler_and_type_registry() -> Result<(), Error> {
    let pool_registry = Arc::new(TypeRegistry::default());
    let mut opts = test_opts()?;
    opts.pool_max_concurrency = Some(1);
    opts.type_registry = Arc::clone(&pool_registry);
    let pool = Pool::new(opts)?;
    let received_messages = Rc::new(Cell::new(0));

    let mut first = pool.get().await?;
    let first_id = first.backend_key().unwrap().process_id();
    let handler_messages = Rc::clone(&received_messages);
    first.set_async_message_handler(move |_: &AsyncMessage| {
        handler_messages.set(handler_messages.get() + 1);
    });
    first.set_type_registry(Arc::new(TypeRegistry::default()));
    first.query_drop("SET application_name = 'first'").await?;
    assert_eq!(received_messages.get(), 1);
    drop(first);

    let mut second = pool.get().await?;
    assert_eq!(second.backend_key().unwrap().process_id(), first_id);
    assert!(std::ptr::eq(
        second.type_registry(),
        Arc::as_ptr(&pool_registry)
    ));
    second.query_drop("SET application_name = 'second'").await?;
    assert_eq!(received_messages.get(), 1);
    Ok(())
}
