#![allow(clippy::panic_in_result_fn)]

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::env;
use zero_postgres::Error;
use zero_postgres::sync::Conn;

thread_local! {
    static ALLOCATION_COUNT: Cell<u64> = const { Cell::new(0) };
}

struct CountingAllocator;

fn count_allocation() {
    ALLOCATION_COUNT.with(|count| count.set(count.get() + 1));
}

// SAFETY: every method forwards to System unchanged.
unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count_allocation();
        // SAFETY: the caller upholds the contract of GlobalAlloc::alloc.
        unsafe { System.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        count_allocation();
        // SAFETY: the caller upholds the contract of GlobalAlloc::alloc_zeroed.
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        count_allocation();
        // SAFETY: the caller upholds the contract of GlobalAlloc::realloc.
        unsafe { System.realloc(ptr, layout, new_size) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: the caller upholds the contract of GlobalAlloc::dealloc.
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

fn get_conn() -> Result<Conn, Error> {
    let db_url =
        env::var("DATABASE_URL").unwrap_or_else(|_| "postgres://localhost/postgres".to_string());
    Conn::new(db_url.as_str())
}

fn uses_tls(conn: &mut Conn) -> Result<bool, Error> {
    let status: Option<(bool,)> =
        conn.query_first("SELECT ssl FROM pg_stat_ssl WHERE pid = pg_backend_pid()")?;
    Ok(status.is_some_and(|(ssl,)| ssl))
}

#[test]
fn second_query_allocation_count() -> Result<(), Error> {
    let mut conn = get_conn()?;
    conn.query_drop("SELECT 1")?;

    let before = ALLOCATION_COUNT.get();
    conn.query_drop("SELECT 1")?;
    let after = ALLOCATION_COUNT.get();

    let rustls_allocation_count = if uses_tls(&mut conn)? { 2 } else { 0 };
    assert_eq!(after - before, 2 + rustls_allocation_count);
    Ok(())
}
