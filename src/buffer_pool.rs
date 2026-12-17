//! Buffer pool for reusing buffers across connections.

use std::mem::ManuallyDrop;
use std::ops::{Deref, DerefMut};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

use crate::BufferSet;

const POOL_CAPACITY: usize = 128;

/// Global buffer pool for reusing buffers across connections.
pub static GLOBAL_BUFFER_POOL: LazyLock<Arc<BufferPool>> =
    LazyLock::new(|| Arc::new(BufferPool::default()));

/// A pooled `BufferSet` that returns itself to the pool on drop.
pub struct PooledBufferSet {
    pool: Arc<BufferPool>,
    inner: ManuallyDrop<BufferSet>,
}

impl PooledBufferSet {
    fn new(pool: Arc<BufferPool>, buffer_set: BufferSet) -> Self {
        Self {
            pool,
            inner: ManuallyDrop::new(buffer_set),
        }
    }
}

impl Deref for PooledBufferSet {
    type Target = BufferSet;

    fn deref(&self) -> &Self::Target {
        &self.inner
    }
}

impl DerefMut for PooledBufferSet {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.inner
    }
}

impl Drop for PooledBufferSet {
    fn drop(&mut self) {
        // SAFETY: inner is never accessed after this
        let buffer_set = unsafe { ManuallyDrop::take(&mut self.inner) };
        self.pool.return_buffer_set(buffer_set);
    }
}

/// Buffer pool for reusing `BufferSet` instances across connections.
#[derive(derive_more::Debug)]
pub struct BufferPool {
    #[debug("..")]
    buffer_sets: Mutex<Vec<BufferSet>>,
    capacity: usize,
    /// When a buffer is returned to the pool, calls `Vec::shrink_to(soft_buffer_cap)`
    pub soft_buffer_cap: Option<usize>,
}

impl BufferPool {
    /// Create a new buffer pool with the given capacity.
    pub fn new(capacity: usize) -> Self {
        Self {
            buffer_sets: Mutex::new(Vec::with_capacity(capacity)),
            capacity,
            soft_buffer_cap: None,
        }
    }

    /// Get a buffer set from the pool, or create a new one if empty.
    pub fn get_buffer_set(self: &Arc<Self>) -> PooledBufferSet {
        let pooled = self
            .buffer_sets
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .pop();
        PooledBufferSet::new(Arc::clone(self), pooled.unwrap_or_default())
    }

    /// Return a buffer set to the pool.
    pub fn return_buffer_set(&self, mut buffer_set: BufferSet) {
        // Clear buffers but preserve capacity up to the soft cap
        buffer_set.read_buffer.clear();
        buffer_set.write_buffer.clear();
        buffer_set.column_buffer.clear();
        buffer_set.type_byte = 0;

        if let Some(soft_buffer_cap) = self.soft_buffer_cap {
            buffer_set.read_buffer.shrink_to(soft_buffer_cap);
            buffer_set.write_buffer.shrink_to(soft_buffer_cap);
            buffer_set.column_buffer.shrink_to(soft_buffer_cap);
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
}
