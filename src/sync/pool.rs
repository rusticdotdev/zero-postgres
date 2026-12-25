use std::mem::ManuallyDrop;
use std::ops::{Deref, DerefMut};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::Instant;

use crate::backoff::{full_jitter, is_permanent};
use crate::error::{Error, Result};
use crate::opts::Opts;

use super::Conn;
use super::semaphore::{Permit, Semaphore};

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

    pub fn get(self: &Arc<Self>) -> Result<PooledConn> {
        let deadline = self
            .opts
            .client_timeout
            .pool_get
            .and_then(|pool_get| Instant::now().checked_add(pool_get));
        let permit = match &self.semaphore {
            Some(semaphore) => Some(semaphore.acquire(deadline)?),
            None => None,
        };
        let conn = 'conn: {
            for _ in 0..MAX_IDLE_PINGS {
                let Some(mut conn) = self.pop_idle() else {
                    break;
                };
                if conn.ping().is_ok() {
                    break 'conn conn;
                }
            }
            let mut attempt = 0;
            loop {
                match Conn::new(self.opts.clone()) {
                    Ok(conn) => break 'conn conn,
                    Err(error) if is_permanent(&error) => return Err(error),
                    Err(_) => {}
                }
                if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                    return Err(Error::Timeout);
                }
                thread::sleep(full_jitter(attempt));
                attempt = attempt.saturating_add(1);
            }
        };
        Ok(PooledConn {
            conn: ManuallyDrop::new(conn),
            pool: Arc::clone(self),
            permit,
        })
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

    fn check_in(&self, mut conn: Conn) {
        if conn.is_broken() {
            return;
        }
        if conn.discard_all().is_err() {
            return;
        }
        let mut conns = self.conns.lock().unwrap_or_else(PoisonError::into_inner);
        if conns.len() < self.max_idle {
            conns.push(conn);
        }
    }
}

pub struct PooledConn {
    pool: Arc<Pool>,
    conn: ManuallyDrop<Conn>,
    permit: Option<Permit>,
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
        self.pool.check_in(conn);
        // Release after check-in so the next permit holder reuses this connection.
        drop(self.permit.take());
    }
}
