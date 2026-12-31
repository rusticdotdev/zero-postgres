//! Asynchronous connection pool.

use std::mem::ManuallyDrop;
use std::ops::{Deref, DerefMut};
use std::sync::{Arc, Mutex, PoisonError};

use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use crate::backoff::{full_jitter, is_permanent};
use crate::error::{Error, Result};
use crate::opts::Opts;

use super::Conn;
use super::conn::timeout;

const MAX_IDLE_PINGS: usize = 2;

pub struct Pool {
    opts: Opts,
    conns: Mutex<Vec<Conn>>,
    max_idle: usize,
    semaphore: Option<Arc<Semaphore>>,
}

impl Pool {
    pub fn new(opts: Opts) -> Result<Self> {
        let semaphore = match opts.pool_max_concurrency {
            Some(0) => {
                return Err(Error::InvalidOpts(
                    "pool_max_concurrency must be greater than 0".into(),
                ));
            }
            Some(n) => Some(Arc::new(Semaphore::new(n))),
            None => None,
        };
        Ok(Self {
            conns: Mutex::new(Vec::new()),
            max_idle: opts.pool_max_idle_conn,
            opts,
            semaphore,
        })
    }

    pub async fn get(self: &Arc<Self>) -> Result<PooledConn> {
        timeout(self.opts.client_timeout.pool_get, async {
            let permit = match &self.semaphore {
                Some(sem) => Some(Arc::clone(sem).acquire_owned().await.map_err(
                    |_unhelpful_err| Error::ProtocolBug("pool semaphore is closed".into()),
                )?),
                None => None,
            };
            let mut attempt = 0;
            let conn = 'conn: loop {
                for _ in 0..MAX_IDLE_PINGS {
                    let Some(mut conn) = self.pop_idle() else {
                        break;
                    };
                    if conn.ping().await.is_ok() {
                        break 'conn conn;
                    }
                }
                match Conn::new(self.opts.clone()).await {
                    Ok(conn) => break 'conn conn,
                    Err(error) if is_permanent(&error) => return Err(error),
                    Err(_) => {}
                }
                tokio::time::sleep(full_jitter(attempt)).await;
                attempt = attempt.saturating_add(1);
            };
            Ok(PooledConn {
                conn: ManuallyDrop::new(conn),
                pool: Arc::clone(self),
                permit,
            })
        })
        .await
    }

    fn pop_idle(&self) -> Option<Conn> {
        loop {
            let conn = self
                .conns
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .pop()?;
            match self.opts.pool_max_lifetime {
                None => return Some(conn),
                Some(max_lifetime) if conn.connected_at.elapsed() < max_lifetime => {
                    return Some(conn);
                }
                Some(_) => {}
            }
        }
    }

    fn check_in(self: &Arc<Self>, mut conn: Conn, permit: Option<OwnedSemaphorePermit>) {
        if conn.is_broken() {
            return;
        }
        // Without a runtime (e.g. during shutdown) the connection cannot be
        // reset, so it is dropped instead of returned to the pool.
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let pool = Arc::clone(self);
        handle.spawn(async move {
            if conn
                .reset(Arc::clone(&pool.opts.type_registry))
                .await
                .is_ok()
            {
                let mut conns = pool.conns.lock().unwrap_or_else(PoisonError::into_inner);
                if conns.len() < pool.max_idle {
                    conns.push(conn);
                }
            }
            drop(permit);
        });
    }
}

pub struct PooledConn {
    pool: Arc<Pool>,
    conn: ManuallyDrop<Conn>,
    permit: Option<OwnedSemaphorePermit>,
}

impl Deref for PooledConn {
    type Target = Conn;
    fn deref(&self) -> &Self::Target {
        &self.conn
    }
}

impl DerefMut for PooledConn {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.conn
    }
}

impl Drop for PooledConn {
    fn drop(&mut self) {
        // SAFETY: conn is never accessed after this
        let conn = unsafe { ManuallyDrop::take(&mut self.conn) };
        self.pool.check_in(conn, self.permit.take());
    }
}
