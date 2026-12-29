//! Going on after a tool that an AI model used has failed. The model is told
//! what went wrong; ending the whole program would help nobody.
//!
//! A failure can happen deep inside the program's own code, which knows nothing
//! of errors that can be caught. So the place on the stack where the tool was
//! called is remembered, and a failure goes straight back there. What the tool
//! was working with is not freed.

use std::arch::naked_asm;
use std::cell::Cell;
use std::ptr::null;

use crate::values::Str;

/// A tool: takes the address of a group with its inputs, gives back text.
pub type Run = unsafe extern "C" fn(*const u64) -> *mut Str;

struct Guard {
    /// Where the stack was, with the registers a function must not change on top.
    stack: Cell<usize>,
    failure: Cell<Option<String>>,
}

thread_local! {
    /// The tool that is running now, if there is one.
    static INNERMOST: Cell<*const Guard> = const { Cell::new(null()) };
}

/// Run a tool. Gives back its text, or what went wrong.
pub unsafe fn run(tool: Run, input: *const u64) -> Result<*mut Str, String> {
    let guard = Guard { stack: Cell::new(0), failure: Cell::new(None) };
    let outside = INNERMOST.replace(&guard);
    let made = unsafe { enter(tool, input, guard.stack.as_ptr()) };
    INNERMOST.set(outside);
    match guard.failure.take() {
        Some(failure) => Err(failure),
        None => Ok(made),
    }
}

/// End the tool that is running, if there is one. Does not come back then.
pub fn tool_failed(what: &str) {
    let guard = INNERMOST.get();
    if !guard.is_null() {
        unsafe {
            (*guard).failure.set(Some(what.to_string()));
            leave((*guard).stack.get());
        }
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
