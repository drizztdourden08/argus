//! The process allocator: `System` plus the live-heap figures of `argus_core::heap`.

use std::alloc::{GlobalAlloc, Layout, System};

use argus_core::heap;

pub struct Counting;

// SAFETY: every call is forwarded unchanged to `System`; the hooks only touch atomics.
#[allow(unsafe_code)] // a GlobalAlloc impl must be unsafe
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let ptr = unsafe { System.alloc(layout) };
        if !ptr.is_null() {
            heap::record_alloc(layout.size());
        }
        ptr
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        let ptr = unsafe { System.alloc_zeroed(layout) };
        if !ptr.is_null() {
            heap::record_alloc(layout.size());
        }
        ptr
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) };
        heap::record_dealloc(layout.size());
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let out = unsafe { System.realloc(ptr, layout, new_size) };
        if !out.is_null() {
            heap::record_realloc(layout.size(), new_size);
        }
        out
    }
}
