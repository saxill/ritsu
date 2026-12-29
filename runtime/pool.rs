//! Memory for small things. Asking the system for every short text and small
//! group is slow, so freed pieces are kept and handed out again.
//!
//! Each thread keeps its own pieces, in sixteen sizes. A piece may be freed on
//! another thread than the one that asked for it; it then stays with that one.

use std::alloc::{Layout, alloc, dealloc};
use std::cell::UnsafeCell;

const STEP: usize = 16;
const BIGGEST: usize = 256;
const CHUNK: usize = 64 * 1024;

struct Pool {
    /// For each size, a freed piece. Each points at the next one.
    free: [*mut u8; BIGGEST / STEP + 1],
    /// What is left of the last chunk from the system.
    next: *mut u8,
    left: usize,
}

thread_local! {
    static POOL: UnsafeCell<Pool> =
        const { UnsafeCell::new(Pool { free: [std::ptr::null_mut(); BIGGEST / STEP + 1], next: std::ptr::null_mut(), left: 0 }) };
}

/// With RITSU_MEMORY set, every piece comes from the system, so that tools for
/// finding memory mistakes see it. Set once, before anything is handed out.
static mut CHECKING: bool = false;

pub fn prepare() {
    unsafe { CHECKING = std::env::var_os("RITSU_MEMORY").is_some() };
}

fn system(size: usize) -> *mut u8 {
    let at = Layout::from_size_align(size, STEP).map_or(std::ptr::null_mut(), |layout| unsafe { alloc(layout) });
    if at.is_null() {
        eprintln!("the program ran out of memory");
        std::process::exit(1);
    }
    at
}

/// A piece of at least this many bytes. `size` must not be 0.
#[inline]
pub fn take(size: usize) -> *mut u8 {
    if size > BIGGEST || unsafe { CHECKING } {
        return system(size);
    }
    let class = size.div_ceil(STEP);
    POOL.with(|pool| unsafe {
        let pool = &mut *pool.get();
        let at = pool.free[class];
        if !at.is_null() {
            pool.free[class] = at.cast::<*mut u8>().read();
            return at;
        }
        let size = class * STEP;
        if pool.left < size {
            pool.next = system(CHUNK);
            pool.left = CHUNK;
        }
        let at = pool.next;
        pool.next = at.add(size);
        pool.left -= size;
        at
    })
}

/// Give back a piece from `take`, with the size that was asked for.
#[inline]
pub unsafe fn give(at: *mut u8, size: usize) {
    unsafe {
        if size > BIGGEST || CHECKING {
            dealloc(at, Layout::from_size_align_unchecked(size, STEP));
            return;
        }
        POOL.with(|pool| {
            let pool = &mut *pool.get();
            let class = size.div_ceil(STEP);
            at.cast::<*mut u8>().write(pool.free[class]);
            pool.free[class] = at;
        });
    }
}
