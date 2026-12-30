//! Memory for small things. Asking the system for every short text and small
//! group is slow, so freed pieces are kept and handed out again.
//!
//! Each thread keeps its own pieces, in sixteen sizes. A piece may be freed on
//! another thread than the one that asked for it; it then stays with that one.
//!
//! While a "try" is running, every piece that is made is also linked in a ring,
//! so that all of them can be found and freed if something fails: guard.rs.

use std::alloc::{Layout, alloc, dealloc};
use std::cell::UnsafeCell;
use std::ptr::null_mut;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

const STEP: usize = 16;
const BIGGEST: usize = 256;
const SIZES: usize = BIGGEST / STEP + 1;
/// Pieces are cut from chunks. Each chunk starts at a multiple of its size, so
/// that a piece's chunk can be found from the piece.
const CHUNK: usize = 64 * 1024;
/// How much is asked from the system at a time.
const BLOCK: usize = 16 * CHUNK;

/// What a piece is, as far as freeing it goes.
#[derive(Clone, Copy, PartialEq)]
#[repr(u64)]
pub enum What {
    /// Text or a group: nothing but the piece itself.
    Plain,
    List,
    Dict,
}

/// Comes before a piece that can be found again. The pieces of a ring point at
/// each other in both directions; a piece on its own points at itself.
#[repr(C)]
pub struct Links {
    prev: *mut Links,
    next: *mut Links,
    size: usize,
    what: What,
}

const LINKS: usize = size_of::<Links>();

/// The first bytes of a chunk.
#[repr(C)]
struct Chunk {
    /// Whether there are `Links` before each of its pieces.
    linked: bool,
}

/// Pieces of one sort, with or without links.
struct Store {
    /// For each size, a freed piece. Each points at the next one.
    free: [*mut u8; SIZES],
    /// What is left of the last chunk.
    next: *mut u8,
    left: usize,
}

impl Store {
    const EMPTY: Store = Store { free: [null_mut(); SIZES], next: null_mut(), left: 0 };
}

pub struct Pool {
    plain: Store,
    linked: Store,
    /// What is left of the last block.
    chunk: *mut u8,
    chunks: usize,
    /// Any piece of the ring that new pieces go in, if there is one.
    ring: *mut Links,
    /// Every new piece needs links.
    links: bool,
    /// Pieces handed out and given back, for finding leaks.
    made: u64,
    freed: u64,
}

// The pieces of a pool belong to whoever has the pool.
unsafe impl Send for Pool {}

impl Pool {
    const EMPTY: Pool = Pool { plain: Store::EMPTY, linked: Store::EMPTY, chunk: null_mut(), chunks: 0, ring: null_mut(), links: false, made: 0, freed: 0 };
}

thread_local! {
    static POOL: UnsafeCell<Pool> = const { UnsafeCell::new(Pool::EMPTY) };
}

/// With RITSU_MEMORY=1, every piece comes from the system, so that tools for
/// finding memory mistakes see it. Set once, before anything is handed out.
static CHECKING: AtomicBool = AtomicBool::new(false);
/// Whether there may be pieces with links. From then on that has to be looked at.
static LINKED: AtomicBool = AtomicBool::new(false);

fn checking() -> bool {
    CHECKING.load(Ordering::Relaxed)
}

fn linked() -> bool {
    LINKED.load(Ordering::Relaxed)
}

pub fn prepare() {
    let checking = std::env::var_os("RITSU_MEMORY").is_some_and(|how| how != "pool");
    CHECKING.store(checking, Ordering::Relaxed);
    LINKED.store(checking, Ordering::Relaxed);
    with(|pool| pool.links = checking);
}

#[inline]
fn with<R>(work: impl FnOnce(&mut Pool) -> R) -> R {
    POOL.with(|pool| work(unsafe { &mut *pool.get() }))
}

fn system(size: usize, align: usize) -> *mut u8 {
    let at = Layout::from_size_align(size, align).map_or(null_mut(), |layout| unsafe { alloc(layout) });
    if at.is_null() {
        eprintln!("the program ran out of memory");
        std::process::exit(1);
    }
    at
}

impl Pool {
    /// A piece without links goes in `plain`, one with links in `linked`.
    #[inline]
    fn cut(&mut self, class: usize, linked: bool) -> *mut u8 {
        let store = if linked { &mut self.linked } else { &mut self.plain };
        let at = store.free[class];
        if !at.is_null() {
            store.free[class] = unsafe { at.cast::<*mut u8>().read() };
            return at;
        }
        let size = class * STEP + if linked { LINKS } else { 0 };
        if store.left < size {
            self.new_chunk(linked);
        }
        let store = if linked { &mut self.linked } else { &mut self.plain };
        let at = store.next;
        store.next = unsafe { at.add(size) };
        store.left -= size;
        if linked { unsafe { at.add(LINKS) } } else { at }
    }

    #[cold]
    fn new_chunk(&mut self, linked: bool) {
        if self.chunks == 0 {
            self.chunk = system(BLOCK, CHUNK);
            self.chunks = BLOCK / CHUNK;
        }
        let at = self.chunk;
        self.chunk = at.wrapping_add(CHUNK);
        self.chunks -= 1;
        unsafe { at.cast::<Chunk>().write(Chunk { linked }) };
        let store = if linked { &mut self.linked } else { &mut self.plain };
        store.next = unsafe { at.add(STEP) };
        store.left = CHUNK - STEP;
    }
}

/// A piece of at least this many bytes. `size` must not be 0.
#[inline]
pub fn take(size: usize, what: What) -> *mut u8 {
    with(|pool| {
        pool.made += 1;
        if size > BIGGEST || pool.links {
            return take_linked(pool, size, what);
        }
        pool.cut(size.div_ceil(STEP), false)
    })
}

/// Give back a piece from `take`, with the size that was asked for.
#[inline]
pub unsafe fn give(at: *mut u8, size: usize) {
    with(|pool| unsafe {
        pool.freed += 1;
        if size > BIGGEST || linked() {
            return give_linked(pool, at, size);
        }
        put_back(&mut pool.plain, at, size);
    });
}

#[inline]
unsafe fn put_back(store: &mut Store, at: *mut u8, size: usize) {
    let class = size.div_ceil(STEP);
    unsafe { at.cast::<*mut u8>().write(store.free[class]) };
    store.free[class] = at;
}

/// Big pieces always have links, whether or not a "try" is running.
fn take_linked(pool: &mut Pool, size: usize, what: What) -> *mut u8 {
    let at = if size > BIGGEST || checking() {
        system(size + LINKS, STEP).wrapping_add(LINKS)
    } else {
        pool.cut(size.div_ceil(STEP), true)
    };
    unsafe {
        let links = links(at);
        links.write(Links { prev: links, next: links, size, what });
        if !pool.ring.is_null() {
            join(pool.ring, links);
        }
    }
    at
}

unsafe fn give_linked(pool: &mut Pool, at: *mut u8, size: usize) {
    unsafe {
        if !has_links(at, size) {
            return put_back(&mut pool.plain, at, size);
        }
        let links = links(at);
        part(links);
        if size > BIGGEST || checking() {
            dealloc(links.cast(), Layout::from_size_align_unchecked(size + LINKS, STEP));
        } else {
            put_back(&mut pool.linked, at, size);
        }
    }
}

unsafe fn links(at: *mut u8) -> *mut Links {
    unsafe { at.sub(LINKS).cast() }
}

unsafe fn has_links(at: *mut u8, size: usize) -> bool {
    unsafe { size > BIGGEST || checking() || (*at.map_addr(|a| a & !(CHUNK - 1)).cast::<Chunk>()).linked }
}

// ---- rings

/// Make one ring of two. A piece on its own is a ring too.
pub unsafe fn join(a: *mut Links, b: *mut Links) {
    unsafe {
        let (after_a, before_b) = ((*a).next, (*b).prev);
        (*a).next = b;
        (*b).prev = a;
        (*before_b).next = after_a;
        (*after_a).prev = before_b;
    }
}

/// Take a piece out of its ring.
pub unsafe fn part(links: *mut Links) {
    unsafe {
        let (prev, next) = ((*links).prev, (*links).next);
        (*prev).next = next;
        (*next).prev = prev;
        (*links).prev = links;
        (*links).next = links;
    }
}

/// Put a piece in another ring, or in none.
pub unsafe fn move_to(at: *mut u8, size: usize, ring: *mut Links) {
    unsafe {
        if linked() && has_links(at, size) || size > BIGGEST {
            let links = links(at);
            part(links);
            if !ring.is_null() {
                join(ring, links);
            }
        }
    }
}

/// The start of a new ring, which is not a piece itself.
pub const fn new_ring() -> Links {
    Links { prev: null_mut(), next: null_mut(), size: 0, what: What::Plain }
}

/// Put every new piece in this ring from now on, or in none. Gives back the
/// ring that was used until now.
pub unsafe fn use_ring(ring: *mut Links) -> *mut Links {
    unsafe {
        if !ring.is_null() {
            LINKED.store(true, Ordering::Relaxed);
            if (*ring).next.is_null() {
                (*ring).prev = ring;
                (*ring).next = ring;
            }
        }
        with(|pool| {
            pool.links = checking() || !ring.is_null();
            std::mem::replace(&mut pool.ring, ring)
        })
    }
}

/// Whether new pieces go in a ring, so that they are freed if something fails.
pub fn has_ring() -> bool {
    with(|pool| !pool.ring.is_null())
}

/// Put everything in a ring that another thread used in the ring of this one.
pub unsafe fn take_over(ring: *mut Links) {
    let own = with(|pool| pool.ring);
    unsafe {
        if !own.is_null() && !(*ring).next.is_null() {
            join(own, ring);
            part(ring);
        }
    }
}

/// Free every piece in a ring. What lists and dicts have besides is freed by `inside`.
pub unsafe fn free_ring(ring: *mut Links, inside: impl Fn(*mut u8, What)) {
    unsafe {
        while (*ring).next != ring {
            let links = (*ring).next;
            let at = links.cast::<u8>().add(LINKS);
            inside(at, (*links).what);
            give(at, (*links).size);
        }
    }
}

// ---- threads

/// The pools of threads that have ended, for later ones to use.
static SPARE: Mutex<Vec<Pool>> = Mutex::new(Vec::new());

/// Give a new thread a pool. The thread that waits for it calls `finished`
/// with what `leave` gave back.
pub fn enter() {
    let spare = SPARE.lock().ok().and_then(|mut spare| spare.pop());
    with(|pool| {
        *pool = spare.unwrap_or(Pool::EMPTY);
        pool.links = checking();
    });
}

pub fn leave() -> (u64, u64) {
    let mut pool = with(|pool| std::mem::replace(pool, Pool::EMPTY));
    let counts = (std::mem::take(&mut pool.made), std::mem::take(&mut pool.freed));
    if let Ok(mut spare) = SPARE.lock() {
        spare.push(pool);
    }
    counts
}

pub fn finished((made, freed): (u64, u64)) {
    with(|pool| {
        pool.made += made;
        pool.freed += freed;
    });
}

/// Whether memory that is never freed has to be reported.
pub fn is_checked() -> bool {
    std::env::var_os("RITSU_MEMORY").is_some()
}

pub fn counts() -> (u64, u64) {
    with(|pool| (pool.made, pool.freed))
}
