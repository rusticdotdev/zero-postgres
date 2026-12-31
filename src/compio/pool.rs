//! Asynchronous connection pool for compio (single-threaded, Rc-based).

use std::cell::RefCell;
use std::mem::ManuallyDrop;
use std::ops::{Deref, DerefMut};
use std::rc::Rc;
use std::sync::Arc;

use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use crate::backoff::{full_jitter, is_permanent};
use crate::error::{Error, Result};
use crate::opts::Opts;

use super::Conn;
use super::conn::timeout;

const MAX_IDLE_PINGS: usize = 2;

pub struct Pool {
    opts: Opts,
    conns: RefCell<Vec<Conn>>,
    max_idle: usize,
    semaphore: Option<Arc<Semaphore>>,
}

impl Pool {
    pub fn new(opts: Opts) -> Result<Rc<Self>> {
        let max_idle = opts.pool_max_idle_conn;
        let semaphore = match opts.pool_max_concurrency {
            Some(0) => {
                return Err(Error::InvalidOpts(
                    "pool_max_concurrency must be greater than 0".into(),
                ));
            }
            Some(n) => Some(Arc::new(Semaphore::new(n))),
            None => None,
        };
        Ok(Rc::new(Self {
            opts,
            conns: RefCell::new(Vec::new()),
            max_idle,
            semaphore,
        }))
    }

    pub async fn get(self: &Rc<Self>) -> Result<PooledConn> {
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
                compio::time::sleep(full_jitter(attempt)).await;
                attempt = attempt.saturating_add(1);
            };
            Ok(PooledConn {
                conn: ManuallyDrop::new(conn),
                pool: Rc::clone(self),
                permit,
            })
        })
        .await
    }

    fn pop_idle(&self) -> Option<Conn> {
        loop {
            let conn = self.conns.borrow_mut().pop()?;
            match self.opts.pool_max_lifetime {
                None => return Some(conn),
                Some(max_lifetime) if conn.connected_at.elapsed() < max_lifetime => {
                    return Some(conn);
                }
                Some(_) => {}
            }
        }
    }

    fn check_in(self: &Rc<Self>, mut conn: Conn, permit: Option<OwnedSemaphorePermit>) {
        if conn.is_broken() {
            return;
        }
        let pool = Rc::clone(self);
        let reset = async move {
            if conn
                .reset(Arc::clone(&pool.opts.type_registry))
                .await
                .is_ok()
            {
                let mut conns = pool.conns.borrow_mut();
                if conns.len() < pool.max_idle {
                    conns.push(conn);
                }
            }
            drop(permit);
        };
        // Without a runtime (e.g. during shutdown) the connection cannot be
        // reset, so it is dropped instead of returned to the pool.
        let _ = compio::runtime::Runtime::try_with_current(|rt| rt.spawn(reset).detach());
    }
}

pub struct PooledConn {
    pool: Rc<Pool>,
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
