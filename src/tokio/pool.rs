//! Asynchronous connection pool.

use std::mem::ManuallyDrop;
use std::ops::{Deref, DerefMut};
use std::sync::{Arc, Mutex, PoisonError};

use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use crate::error::{Error, Result};
use crate::opts::Opts;

use super::Conn;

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
        let permit = if let Some(sem) = &self.semaphore {
            Some(
                Arc::clone(sem)
                    .acquire_owned()
                    .await
                    .map_err(|_unhelpful_err| {
                        Error::ProtocolBug("pool semaphore is closed".into())
                    })?,
            )
        } else {
            None
        };
        let conn = loop {
            let idle = self
                .conns
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .pop();
            match idle {
                Some(mut c) => {
                    if c.ping().await.is_ok() {
                        break c;
                    }
                    // Connection dead, try next one
                }
                None => break Conn::new(self.opts.clone()).await?,
            }
        };
        Ok(PooledConn {
            conn: ManuallyDrop::new(conn),
            pool: Arc::clone(self),
            permit,
        })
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
            if conn.discard_all().await.is_ok() {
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
