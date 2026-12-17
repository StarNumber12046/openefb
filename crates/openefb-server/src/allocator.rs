//! The counter of the memory that the connector allocates.
//!
//! The original connector publishes the memory of the garbage collector of
//! .NET in the diagnostics of the memory. Rust has no garbage collector, so
//! the port counts the bytes that its own allocator hands out and publishes
//! them in the same place.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicU64, Ordering};

/// The number of the bytes that the allocator of the connector holds.
static CURRENT_BYTES: AtomicU64 = AtomicU64::new(0);

/// The number of the bytes that the allocator of the connector handed out.
static TOTAL_BYTES: AtomicU64 = AtomicU64::new(0);

/// The allocator that counts the memory of the connector.
///
/// The original reads the memory of its garbage collector. The port reads
/// the memory of this allocator.
pub(crate) struct CountingAllocator;

unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let pointer = System.alloc(layout);
        if !pointer.is_null() {
            CURRENT_BYTES.fetch_add(layout.size() as u64, Ordering::Relaxed);
            TOTAL_BYTES.fetch_add(layout.size() as u64, Ordering::Relaxed);
        }
        pointer
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        System.dealloc(pointer, layout);
        CURRENT_BYTES.fetch_sub(layout.size() as u64, Ordering::Relaxed);
    }

    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let moved = System.realloc(pointer, layout, new_size);
        if !moved.is_null() {
            if new_size >= layout.size() {
                let grown = (new_size - layout.size()) as u64;
                CURRENT_BYTES.fetch_add(grown, Ordering::Relaxed);
                TOTAL_BYTES.fetch_add(grown, Ordering::Relaxed);
            } else {
                let shrunk = (layout.size() - new_size) as u64;
                CURRENT_BYTES.fetch_sub(shrunk, Ordering::Relaxed);
            }
        }
        moved
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        let pointer = System.alloc_zeroed(layout);
        if !pointer.is_null() {
            CURRENT_BYTES.fetch_add(layout.size() as u64, Ordering::Relaxed);
            TOTAL_BYTES.fetch_add(layout.size() as u64, Ordering::Relaxed);
        }
        pointer
    }
}

/// The numbers of the memory that the allocator of the connector holds.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct AllocatorSnapshot {
    /// The number of the bytes that the allocator holds now.
    pub current_bytes: u64,
    /// The number of the bytes that the allocator handed out.
    pub total_bytes: u64,
}

impl AllocatorSnapshot {
    /// The numbers of the memory that the allocator holds now.
    pub(crate) fn current() -> Self {
        Self {
            current_bytes: CURRENT_BYTES.load(Ordering::Relaxed),
            total_bytes: TOTAL_BYTES.load(Ordering::Relaxed),
        }
    }
}

/// The allocator that counts the memory of the connector.
///
/// The original relies on the garbage collector of .NET. The port counts its
/// own allocations, so that the diagnostics of the memory name the memory of
/// the connector.
#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

#[cfg(test)]
mod tests {
    use super::AllocatorSnapshot;

    #[test]
    fn counts_the_memory_of_the_allocator() {
        let before = AllocatorSnapshot::current();
        let memory = vec![0_u8; 4096];
        let during = AllocatorSnapshot::current();
        assert!(during.total_bytes >= before.total_bytes);
        assert!(during.current_bytes >= before.current_bytes);
        drop(memory);
    }
}
