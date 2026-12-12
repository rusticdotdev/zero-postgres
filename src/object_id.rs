use std::sync::atomic::{AtomicU64, Ordering};

// A global counter for connection id, statement id, and portal id
static OBJECT_ID: AtomicU64 = AtomicU64::new(0);

pub(crate) fn next_object_id() -> u64 {
    next_object_ids(1)
}

pub(crate) fn next_object_ids(count: u64) -> u64 {
    OBJECT_ID.fetch_add(count, Ordering::Relaxed)
}
