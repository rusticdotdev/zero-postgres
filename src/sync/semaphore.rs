//! A blocking counting semaphore that grants permits in FIFO order.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, Thread};
use std::time::{Duration, Instant};

use crate::error::{Error, Result};

pub struct Semaphore {
    state: Mutex<State>,
}

struct State {
    /// Only nonzero while `waiters` is empty.
    permits: usize,
    waiters: VecDeque<Arc<Waiter>>,
}

struct Waiter {
    thread: Thread,
    /// Set when `release` hands this waiter a permit.
    granted: AtomicBool,
}

pub struct Permit {
    semaphore: Arc<Semaphore>,
}

impl Semaphore {
    pub fn new(permits: usize) -> Self {
        Self {
            state: Mutex::new(State {
                permits,
                waiters: VecDeque::new(),
            }),
        }
    }

    pub fn acquire(self: &Arc<Self>, deadline: Option<Instant>) -> Result<Permit> {
        let waiter = {
            let mut state = self.lock_state();
            if state.permits > 0 {
                state.permits -= 1;
                return Ok(Permit {
                    semaphore: Arc::clone(self),
                });
            }
            let waiter = Arc::new(Waiter {
                thread: thread::current(),
                granted: AtomicBool::new(false),
            });
            state.waiters.push_back(Arc::clone(&waiter));
            waiter
        };

        // `park` can return spuriously, so it is only a hint to check `granted`.
        while !waiter.granted.load(Ordering::Acquire) {
            let remaining =
                deadline.map(|deadline| deadline.saturating_duration_since(Instant::now()));
            match remaining {
                None => thread::park(),
                Some(Duration::ZERO) => self.stop_waiting(&waiter)?,
                Some(remaining) => thread::park_timeout(remaining),
            }
        }
        Ok(Permit {
            semaphore: Arc::clone(self),
        })
    }

    fn stop_waiting(&self, waiter: &Arc<Waiter>) -> Result<()> {
        let mut state = self.lock_state();
        match state
            .waiters
            .iter()
            .position(|queued| Arc::ptr_eq(queued, waiter))
        {
            Some(position) => {
                state.waiters.remove(position);
                Err(Error::Timeout)
            }
            None => Ok(()),
        }
    }

    fn release(&self) {
        let mut state = self.lock_state();
        let Some(waiter) = state.waiters.pop_front() else {
            state.permits += 1;
            return;
        };
        waiter.granted.store(true, Ordering::Release);
        drop(state);
        waiter.thread.unpark();
    }

    fn lock_state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Drop for Permit {
    fn drop(&mut self) {
        self.semaphore.release();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicUsize;
    use std::sync::mpsc;

    use super::*;

    fn wait_for_waiters(semaphore: &Semaphore, count: usize) {
        while semaphore.lock_state().waiters.len() < count {
            thread::yield_now();
        }
    }

    fn try_acquire(semaphore: &Arc<Semaphore>) -> Option<Permit> {
        let mut state = semaphore.lock_state();
        if state.permits == 0 {
            return None;
        }
        state.permits -= 1;
        Some(Permit {
            semaphore: Arc::clone(semaphore),
        })
    }

    #[test]
    fn never_exceeds_capacity() {
        let semaphore = Arc::new(Semaphore::new(4));
        let active = AtomicUsize::new(0);
        thread::scope(|scope| {
            for _ in 0..16 {
                scope.spawn(|| {
                    for _ in 0..20_000 {
                        let _permit = semaphore.acquire(None).unwrap();
                        let now_active = active.fetch_add(1, Ordering::SeqCst) + 1;
                        assert!(now_active <= 4, "{now_active} permits held at once");
                        active.fetch_sub(1, Ordering::SeqCst);
                    }
                });
            }
        });
        let state = semaphore.lock_state();
        assert_eq!(state.permits, 4);
        assert!(state.waiters.is_empty());
    }

    #[test]
    fn grants_in_arrival_order() {
        let semaphore = Arc::new(Semaphore::new(1));
        let order = Mutex::new(Vec::new());
        let held = semaphore.acquire(None).unwrap();
        thread::scope(|scope| {
            for id in 0..8 {
                let (semaphore, order) = (&semaphore, &order);
                scope.spawn(move || {
                    let _permit = semaphore.acquire(None).unwrap();
                    order.lock().unwrap().push(id);
                });
                // Wait until this thread is queued before starting the next.
                wait_for_waiters(semaphore, id + 1);
            }
            drop(held);
        });
        assert_eq!(*order.lock().unwrap(), (0..8).collect::<Vec<_>>());
    }

    #[test]
    fn released_permit_cannot_be_taken_by_newcomer() {
        let semaphore = Arc::new(Semaphore::new(1));
        let held = semaphore.acquire(None).unwrap();
        let (checked_sender, checked_receiver) = mpsc::channel::<()>();
        thread::scope(|scope| {
            let waiter_semaphore = &semaphore;
            scope.spawn(move || {
                let _permit = waiter_semaphore.acquire(None).unwrap();
                // Hold the permit so it cannot return to the count before the
                // main thread checks.
                checked_receiver.recv().unwrap();
            });
            wait_for_waiters(&semaphore, 1);
            drop(held);
            assert!(try_acquire(&semaphore).is_none());
            checked_sender.send(()).unwrap();
        });
    }

    #[test]
    fn timed_out_waiter_leaves_the_queue() {
        let semaphore = Arc::new(Semaphore::new(1));
        let held = semaphore.acquire(None).unwrap();
        let deadline = Instant::now() + Duration::from_millis(50);
        let result = semaphore.acquire(Some(deadline));
        assert!(matches!(result, Err(Error::Timeout)));
        assert!(Instant::now() >= deadline);
        assert!(semaphore.lock_state().waiters.is_empty());
        drop(held);
        assert!(try_acquire(&semaphore).is_some());
    }

    #[test]
    fn expired_deadline_still_takes_a_free_permit() {
        let semaphore = Arc::new(Semaphore::new(1));
        semaphore.acquire(Some(Instant::now())).unwrap();
    }

    #[test]
    fn grants_racing_with_timeouts_lose_no_permits() {
        let semaphore = Arc::new(Semaphore::new(2));
        let timeouts = AtomicUsize::new(0);
        thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| {
                    for _ in 0..5_000 {
                        match semaphore.acquire(Some(Instant::now() + Duration::from_micros(20))) {
                            Ok(_permit) => thread::yield_now(),
                            Err(_) => {
                                timeouts.fetch_add(1, Ordering::Relaxed);
                            }
                        }
                    }
                });
            }
        });
        assert!(timeouts.load(Ordering::Relaxed) > 0);
        let state = semaphore.lock_state();
        assert_eq!(state.permits, 2);
        assert!(state.waiters.is_empty());
    }
}
