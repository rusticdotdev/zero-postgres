//! Buffer pool for reusing buffers across connections.

use std::mem::ManuallyDrop;
#[cfg(feature = "compio")]
use std::mem::MaybeUninit;
use std::ops::{Deref, DerefMut};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

#[cfg(feature = "compio")]
use compio::buf::{IoBuf, IoBufMut, ReserveError, ReserveExactError, SetLen};

use crate::BufferSet;

const POOL_CAPACITY: usize = 128;

/// Global buffer pool for reusing buffers across connections.
pub static GLOBAL_BUFFER_POOL: LazyLock<Arc<BufferPool>> =
    LazyLock::new(|| Arc::new(BufferPool::default()));

pub trait Poolable: Sized {
    fn return_to(self, pool: &BufferPool);
}

impl Poolable for BufferSet {
    fn return_to(self, pool: &BufferPool) {
        pool.return_buffer_set(self);
    }
}

#[cfg(feature = "compio")]
impl Poolable for Vec<u8> {
    fn return_to(self, pool: &BufferPool) {
        pool.return_buffer(self);
    }
}

/// A pooled buffer that returns itself to the pool on drop.
pub struct PooledBuffer<T: Poolable> {
    pool: Arc<BufferPool>,
    inner: ManuallyDrop<T>,
}

impl<T: Poolable> PooledBuffer<T> {
    pub(crate) fn new(pool: Arc<BufferPool>, buffer: T) -> Self {
        Self {
            pool,
            inner: ManuallyDrop::new(buffer),
        }
    }

    #[cfg(feature = "compio")]
    pub(crate) fn pool_and_buffer(&mut self) -> (&Arc<BufferPool>, &mut T) {
        (&self.pool, &mut self.inner)
    }
}

impl<T: Poolable> Deref for PooledBuffer<T> {
    type Target = T;

    fn deref(&self) -> &Self::Target {
        &self.inner
    }
}

impl<T: Poolable> DerefMut for PooledBuffer<T> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.inner
    }
}

impl<T: Poolable> Drop for PooledBuffer<T> {
    fn drop(&mut self) {
        // SAFETY: inner is never accessed after this
        let buffer = unsafe { ManuallyDrop::take(&mut self.inner) };
        buffer.return_to(&self.pool);
    }
}

#[cfg(feature = "compio")]
impl IoBuf for PooledBuffer<Vec<u8>> {
    fn as_init(&self) -> &[u8] {
        self.inner.as_init()
    }
}

#[cfg(feature = "compio")]
impl SetLen for PooledBuffer<Vec<u8>> {
    unsafe fn set_len(&mut self, len: usize) {
        // SAFETY: the caller upholds the contract of SetLen::set_len.
        unsafe { SetLen::set_len(&mut *self.inner, len) }
    }
}

#[cfg(feature = "compio")]
impl IoBufMut for PooledBuffer<Vec<u8>> {
    unsafe fn as_uninit(&mut self) -> &mut [MaybeUninit<u8>] {
        // SAFETY: the caller upholds the contract of IoBufMut::as_uninit.
        unsafe { self.inner.as_uninit() }
    }

    fn reserve(&mut self, len: usize) -> Result<(), ReserveError> {
        IoBufMut::reserve(&mut *self.inner, len)
    }

    fn reserve_exact(&mut self, len: usize) -> Result<(), ReserveExactError> {
        IoBufMut::reserve_exact(&mut *self.inner, len)
    }
}

/// Buffer pool for reusing `BufferSet` instances across connections.
#[derive(derive_more::Debug)]
pub struct BufferPool {
    #[debug("..")]
    buffer_sets: Mutex<Vec<BufferSet>>,
    #[cfg(feature = "compio")]
    #[debug("..")]
    buffers: Mutex<Vec<Vec<u8>>>,
    capacity: usize,
    /// When a buffer is returned to the pool, calls `Vec::shrink_to(soft_buffer_cap)`
    pub soft_buffer_cap: Option<usize>,
}

impl BufferPool {
    /// Create a new buffer pool with the given capacity.
    pub fn new(capacity: usize) -> Self {
        Self {
            buffer_sets: Mutex::new(Vec::with_capacity(capacity)),
            #[cfg(feature = "compio")]
            buffers: Mutex::new(Vec::new()),
            capacity,
            soft_buffer_cap: None,
        }
    }

    /// Get a buffer set from the pool, or create a new one if empty.
    pub fn get_buffer_set(self: &Arc<Self>) -> PooledBuffer<BufferSet> {
        let pooled = self
            .buffer_sets
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .pop();
        PooledBuffer::new(Arc::clone(self), pooled.unwrap_or_default())
    }

    /// Return a buffer set to the pool.
    pub fn return_buffer_set(&self, mut buffer_set: BufferSet) {
        // Clear buffers but preserve capacity up to the soft cap
        buffer_set.clear();

        if let Some(soft_buffer_cap) = self.soft_buffer_cap {
            buffer_set.shrink_to(soft_buffer_cap);
        }

        // Ignore if pool is full
        let mut buffer_sets = self
            .buffer_sets
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if buffer_sets.len() < self.capacity {
            buffer_sets.push(buffer_set);
        }
    }

    #[cfg(feature = "compio")]
    pub(crate) fn refill(&self, buffer: &mut Vec<u8>) {
        if buffer.capacity() == 0 {
            let pooled = self
                .buffers
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .pop();
            *buffer = pooled.unwrap_or_default();
        }
    }

    #[cfg(feature = "compio")]
    fn return_buffer(&self, mut buffer: Vec<u8>) {
        buffer.clear();

        if let Some(soft_buffer_cap) = self.soft_buffer_cap {
            buffer.shrink_to(soft_buffer_cap);
        }

        if buffer.capacity() == 0 {
            return;
        }
        let mut buffers = self.buffers.lock().unwrap_or_else(PoisonError::into_inner);
        if buffers.len() < self.capacity {
            buffers.push(buffer);
        }
    }
}

impl Default for BufferPool {
    fn default() -> Self {
        Self::new(POOL_CAPACITY)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_at_most_capacity_buffer_sets() {
        for capacity in [0, 1, 2] {
            let pool = Arc::new(BufferPool::new(capacity));
            let taken = [(); 3].map(|()| pool.get_buffer_set());
            drop(taken);
            assert_eq!(pool.buffer_sets.lock().unwrap().len(), capacity);
        }
    }

    #[cfg(feature = "compio")]
    #[test]
    fn keeps_at_most_capacity_buffers() {
        for capacity in [0, 1, 2] {
            let pool = Arc::new(BufferPool::new(capacity));
            let taken =
                [(); 3].map(|()| PooledBuffer::new(Arc::clone(&pool), Vec::<u8>::with_capacity(8)));
            drop(taken);
            assert_eq!(pool.buffers.lock().unwrap().len(), capacity);
        }
    }

    #[cfg(feature = "compio")]
    #[test]
    fn unallocated_buffer_is_not_pooled() {
        let pool = Arc::new(BufferPool::default());
        drop(PooledBuffer::new(Arc::clone(&pool), Vec::<u8>::new()));
        assert!(pool.buffers.lock().unwrap().is_empty());
    }

    #[cfg(feature = "compio")]
    #[test]
    fn refill_reuses_a_returned_buffer_only_for_an_unallocated_one() {
        let pool = Arc::new(BufferPool::default());
        let returned = b"returned".to_vec();
        let returned_ptr = returned.as_ptr();
        drop(PooledBuffer::new(Arc::clone(&pool), returned));

        let mut allocated = b"allocated".to_vec();
        pool.refill(&mut allocated);
        assert_eq!(allocated, b"allocated");

        let mut unallocated = Vec::new();
        pool.refill(&mut unallocated);
        assert!(unallocated.is_empty());
        assert_eq!(unallocated.as_ptr(), returned_ptr);
        assert!(pool.buffers.lock().unwrap().is_empty());
    }
}
