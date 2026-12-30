//! Going on after something has failed: "try" in a program, and tools that AI
//! models use. A model is told what went wrong; ending the whole program would
//! help nobody.
//!
//! A failure can happen deep inside the program's own code, which spends no
//! time on looking whether anything failed. So the place on the stack where the
//! "try" started is remembered, and a failure goes straight back there. Every
//! piece of memory that was made since then is freed, except what was given to
//! a variable of outside: the compiler asks `rt_keep` for that.
//!
//! Work that is done in parallel runs this way too, each piece on its thread,
//! and so does every page that a visitor opens.

use std::arch::naked_asm;
use std::cell::{Cell, UnsafeCell};
use std::ptr::{null, null_mut};

use crate::pool::{self, Links};
use crate::values::{self, Kind, Str, new_text};
use crate::web::Reply;

/// A tool: takes the address of a group with its inputs, gives back text.
pub type Run = unsafe extern "C" fn(*const u64) -> *mut Str;

/// The lines inside a "try": takes the address of the variables it shares with
/// what is around it, and says how it ended.
type Lines = unsafe extern "C" fn(*mut u64) -> i64;

pub struct Failure {
    pub line: i64,
    pub what: String,
    pub end: End,
}

/// What ended the work.
pub enum End {
    Failed,
    /// The program itself wants to end, with this status.
    Exit(i64),
    /// The page is done, and this is its answer.
    Stop(Box<Reply>),
}

/// Why something runs in here.
#[derive(Clone, Copy, PartialEq)]
pub enum Way {
    /// The program itself says what went wrong, or does not care.
    Try,
    /// The person who runs the program has to be told too.
    Tool,
    /// The thread that waits for this passes a failure on. Nothing goes on
    /// after one unless something further out is guarded.
    Piece { is_guarded: bool },
    /// Someone opened a page. The person who runs the program is told.
    Page,
}

struct Guard {
    /// Where the stack was, with the registers a function must not change on top.
    stack: Cell<usize>,
    failure: Cell<Option<Failure>>,
    /// The one that was running when this one started.
    outside: *const Guard,
    /// Every piece of memory made since then.
    ring: UnsafeCell<Links>,
    way: Way,
}

thread_local! {
    /// What is running now, if anything is.
    static INNERMOST: Cell<*const Guard> = const { Cell::new(null()) };
}

/// Run something. Gives back its result, or what went wrong.
pub unsafe fn run(work: Run, input: *const u64, way: Way) -> Result<*mut Str, Failure> {
    let outside = INNERMOST.get();
    let guard = Guard { stack: Cell::new(0), failure: Cell::new(None), outside, ring: UnsafeCell::new(pool::new_ring()), way };
    unsafe {
        let ring = guard.ring.get();
        if way == (Way::Piece { is_guarded: false }) {
            INNERMOST.set(&guard);
            let made = enter(work, input, guard.stack.as_ptr());
            INNERMOST.set(outside);
            pool::use_ring(null_mut());
            return guard.failure.take().map_or(Ok(made), Err);
        }
        let ring_outside = pool::use_ring(ring);
        INNERMOST.set(&guard);
        let made = enter(work, input, guard.stack.as_ptr());
        INNERMOST.set(outside);
        pool::use_ring(ring_outside);
        match guard.failure.take() {
            Some(failure) => {
                values::free_ring(ring);
                Err(failure)
            }
            None => {
                // What was made now belongs to what is around this.
                if !ring_outside.is_null() {
                    pool::join(ring_outside, ring);
                }
                pool::part(ring);
                Ok(made)
            }
        }
    }
}

/// Whether nobody has to be told about a failure right now.
pub fn is_quiet() -> bool {
    unsafe { INNERMOST.get().as_ref() }.is_some_and(|guard| !matches!(guard.way, Way::Tool | Way::Page))
}

/// End what is running, if there is anything. Does not come back then.
pub fn failed(line: i64, what: String) {
    if let Some(guard) = unsafe { INNERMOST.get().as_ref() } {
        guard.failure.set(Some(Failure { line, what, end: End::Failed }));
        unsafe { leave(guard.stack.get()) };
    }
}

/// End the piece of parallel work this thread is doing, if it is doing any,
/// because the program wants to end. No "try" in it stops that.
pub fn exit(code: i64) {
    let mut guard = INNERMOST.get();
    while let Some(this) = unsafe { guard.as_ref() } {
        if let Way::Piece { .. } = this.way {
            this.failure.set(Some(Failure { line: 0, what: String::new(), end: End::Exit(code) }));
            unsafe { leave(this.stack.get()) };
        }
        guard = this.outside;
    }
}

/// End the page that is running with this answer. No "try" in it stops that.
/// Comes back if there is no page.
pub fn stop(reply: Reply) {
    let mut guard = INNERMOST.get();
    while let Some(this) = unsafe { guard.as_ref() } {
        let end = match this.way {
            Way::Try => {
                // Its memory is freed with that of what is around it.
                if let Some(outside) = unsafe { this.outside.as_ref() } {
                    unsafe {
                        pool::join(outside.ring.get(), this.ring.get());
                        pool::part(this.ring.get());
                    }
                }
                guard = this.outside;
                continue;
            }
            // An AI model asked for this, and goes on with what it is told.
            Way::Tool => Failure { line: 0, what: reply.words(), end: End::Failed },
            Way::Piece { .. } | Way::Page => Failure { line: 0, what: String::new(), end: End::Stop(Box::new(reply)) },
        };
        this.failure.set(Some(end));
        unsafe { leave(this.stack.get()) };
    }
}

/// Run the lines of a "try". Gives back how they ended, or -1 if something
/// failed. `why` is then what went wrong, unless it is null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_try(lines: Lines, shared: *mut u64, why: *mut *mut Str) -> i64 {
    unsafe {
        // The result of both is one register.
        let lines = std::mem::transmute::<Lines, Run>(lines);
        match run(lines, shared, Way::Try) {
            Ok(end) => end as i64,
            Err(failure) => {
                if !why.is_null() {
                    *why = new_text(&failure.what);
                }
                -1
            }
        }
    }
}

/// A value is about to be given to a variable of `up` "try"s further out.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_keep(word: u64, kind: &Kind, up: i64) {
    unsafe {
        let mut guard = INNERMOST.get();
        for _ in 0..up {
            guard = (*guard).outside;
        }
        // Parallel work that nothing guards has no ring.
        let guarded = guard.as_ref().filter(|guard| guard.way != Way::Piece { is_guarded: false });
        let ring = guarded.map_or(null_mut(), |guard| guard.ring.get());
        values::keep(word, kind, ring);
    }
}

/// A value was taken out of a list or dict of outside. Gives back one that is
/// freed if something fails.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_adopt(word: u64, kind: &Kind) -> u64 {
    unsafe {
        let made = values::copy(word, kind);
        values::free(word, kind);
        made
    }
}

// "enter" puts the registers that belong to its caller on the stack, notes
// where that is, and calls the tool. "leave" goes back to that place from
// anywhere below it, and then does what "enter" does at its end.

#[cfg(all(target_arch = "x86_64", unix))]
macro_rules! finish {
    ($($start:literal),*) => {
        naked_asm!($($start,)* "add rsp, 8", "pop r15", "pop r14", "pop r13", "pop r12", "pop rbx", "pop rbp", "ret")
    };
}

#[cfg(all(target_arch = "x86_64", unix))]
#[unsafe(naked)]
unsafe extern "C" fn enter(tool: Run, input: *const u64, stack: *mut usize) -> *mut Str {
    finish!(
        "push rbp", "push rbx", "push r12", "push r13", "push r14", "push r15", "sub rsp, 8",
        "mov [rdx], rsp",
        "mov rax, rdi",
        "mov rdi, rsi",
        "call rax"
    )
}

#[cfg(all(target_arch = "x86_64", unix))]
#[unsafe(naked)]
unsafe extern "C" fn leave(stack: usize) -> ! {
    finish!("mov rsp, rdi", "xor eax, eax")
}

// Windows has more registers that must not change, and wants 32 free bytes
// below every call.
#[cfg(all(target_arch = "x86_64", windows))]
macro_rules! finish {
    ($($start:literal),*) => {
        naked_asm!(
            $($start,)*
            "movaps xmm6, [rsp + 32]", "movaps xmm7, [rsp + 48]", "movaps xmm8, [rsp + 64]", "movaps xmm9, [rsp + 80]",
            "movaps xmm10, [rsp + 96]", "movaps xmm11, [rsp + 112]", "movaps xmm12, [rsp + 128]", "movaps xmm13, [rsp + 144]",
            "movaps xmm14, [rsp + 160]", "movaps xmm15, [rsp + 176]",
            "add rsp, 200",
            "pop r15", "pop r14", "pop r13", "pop r12", "pop rsi", "pop rdi", "pop rbx", "pop rbp", "ret"
        )
    };
}

#[cfg(all(target_arch = "x86_64", windows))]
#[unsafe(naked)]
unsafe extern "C" fn enter(tool: Run, input: *const u64, stack: *mut usize) -> *mut Str {
    finish!(
        "push rbp", "push rbx", "push rdi", "push rsi", "push r12", "push r13", "push r14", "push r15", "sub rsp, 200",
        "movaps [rsp + 32], xmm6", "movaps [rsp + 48], xmm7", "movaps [rsp + 64], xmm8", "movaps [rsp + 80], xmm9",
        "movaps [rsp + 96], xmm10", "movaps [rsp + 112], xmm11", "movaps [rsp + 128], xmm12", "movaps [rsp + 144], xmm13",
        "movaps [rsp + 160], xmm14", "movaps [rsp + 176], xmm15",
        "mov [r8], rsp",
        "mov rax, rcx",
        "mov rcx, rdx",
        "call rax"
    )
}

#[cfg(all(target_arch = "x86_64", windows))]
#[unsafe(naked)]
unsafe extern "C" fn leave(stack: usize) -> ! {
    finish!("mov rsp, rcx", "xor eax, eax")
}

#[cfg(target_arch = "aarch64")]
macro_rules! finish {
    ($($start:literal),*) => {
        naked_asm!(
            $($start,)*
            "ldp x19, x20, [sp, #16]", "ldp x21, x22, [sp, #32]", "ldp x23, x24, [sp, #48]", "ldp x25, x26, [sp, #64]",
            "ldp x27, x28, [sp, #80]", "ldp d8, d9, [sp, #96]", "ldp d10, d11, [sp, #112]", "ldp d12, d13, [sp, #128]",
            "ldp d14, d15, [sp, #144]", "ldp x29, x30, [sp], #160", "ret"
        )
    };
}

#[cfg(target_arch = "aarch64")]
#[unsafe(naked)]
unsafe extern "C" fn enter(tool: Run, input: *const u64, stack: *mut usize) -> *mut Str {
    finish!(
        "stp x29, x30, [sp, #-160]!",
        "stp x19, x20, [sp, #16]", "stp x21, x22, [sp, #32]", "stp x23, x24, [sp, #48]", "stp x25, x26, [sp, #64]",
        "stp x27, x28, [sp, #80]", "stp d8, d9, [sp, #96]", "stp d10, d11, [sp, #112]", "stp d12, d13, [sp, #128]",
        "stp d14, d15, [sp, #144]",
        "mov x9, sp",
        "str x9, [x2]",
        "mov x9, x0",
        "mov x0, x1",
        "blr x9"
    )
}

#[cfg(target_arch = "aarch64")]
#[unsafe(naked)]
unsafe extern "C" fn leave(stack: usize) -> ! {
    finish!("mov sp, x0", "mov x0, #0")
}
