//! Getting a program going on each system, and noticing when its stack is full.
//!
//! Without this, endless recursion would end in a bare "segmentation fault".

use std::sync::OnceLock;

const MESSAGE: &[u8] = b"the program ran out of stack: a function probably calls itself forever\n";

/// What was written after the program's name when it was started.
static ARGS: OnceLock<Vec<String>> = OnceLock::new();

pub fn args() -> &'static [String] {
    ARGS.get().map_or(&[], Vec::as_slice)
}

pub use system::{Spare, allow_many_files, ignore_hang_ups};

fn prepare() {
    crate::pool::prepare();
    crate::dict::prepare();
}

#[cfg(unix)]
mod system {
    use std::ffi::{CStr, c_char};

    use super::{ARGS, MESSAGE, prepare};

    #[cfg(target_os = "macos")]
    mod layout {
        #[repr(C)]
        pub struct SigAction {
            pub handler: extern "C" fn(i32),
            pub mask: u32,
            pub flags: i32,
        }

        #[repr(C)]
        pub struct SignalStack {
            pub base: *mut u8,
            pub size: usize,
            pub flags: i32,
        }

        pub const SIGBUS: i32 = 10;
        pub const ON_SIGNAL_STACK: i32 = 1;
        pub const NO_MASK: u32 = 0;
        pub const DISABLE: i32 = 4;

        pub fn action(handler: extern "C" fn(i32)) -> SigAction {
            SigAction { handler, mask: NO_MASK, flags: ON_SIGNAL_STACK }
        }
    }

    #[cfg(target_os = "linux")]
    mod layout {
        #[repr(C)]
        pub struct SigAction {
            pub handler: extern "C" fn(i32),
            pub mask: [u64; 16],
            pub flags: i32,
            pub restorer: usize,
        }

        #[repr(C)]
        pub struct SignalStack {
            pub base: *mut u8,
            pub flags: i32,
            pub size: usize,
        }

        pub const SIGBUS: i32 = 7;
        pub const ON_SIGNAL_STACK: i32 = 0x0800_0000;
        pub const DISABLE: i32 = 2;

        pub fn action(handler: extern "C" fn(i32)) -> SigAction {
            SigAction { handler, mask: [0; 16], flags: ON_SIGNAL_STACK, restorer: 0 }
        }
    }

    use layout::*;

    const SIGSEGV: i32 = 11;

    unsafe extern "C" {
        fn sigaction(signal: i32, new: *const SigAction, old: *mut SigAction) -> i32;
        fn sigaltstack(new: *const SignalStack, old: *mut SignalStack) -> i32;
        fn write(fd: i32, buffer: *const u8, length: usize) -> isize;
        fn _exit(status: i32) -> !;
        fn signal(signal: i32, handler: usize) -> usize;
    }

    /// Someone who hangs up in the middle of an answer must not end the program.
    pub fn ignore_hang_ups() {
        const SIGPIPE: i32 = 13;
        const IGNORE: usize = 1;
        unsafe { signal(SIGPIPE, IGNORE) };
    }

    /// Each visitor needs an open file, and some systems give a program only 256.
    pub fn allow_many_files() {
        const FILES: i32 = if cfg!(target_os = "macos") { 8 } else { 7 };
        const WANTED: u64 = 4096;
        #[repr(C)]
        struct Limit {
            now: u64,
            most: u64,
        }
        unsafe extern "C" {
            fn getrlimit(what: i32, limit: *mut Limit) -> i32;
            fn setrlimit(what: i32, limit: *const Limit) -> i32;
        }
        let mut limit = Limit { now: 0, most: 0 };
        unsafe {
            if getrlimit(FILES, &mut limit) == 0 && limit.now < WANTED {
                limit.now = WANTED.min(limit.most);
                setrlimit(FILES, &limit);
            }
        }
    }

    /// Some stack for a thread to say that its own is full.
    pub struct Spare(#[allow(dead_code)] Vec<u8>);

    impl Spare {
        pub fn new() -> Spare {
            let mut room = vec![0u8; 64 * 1024];
            let stack = SignalStack { base: room.as_mut_ptr(), size: room.len(), flags: 0 };
            unsafe { sigaltstack(&stack, std::ptr::null_mut()) };
            Spare(room)
        }
    }

    impl Drop for Spare {
        fn drop(&mut self) {
            let none = SignalStack { base: std::ptr::null_mut(), size: 64 * 1024, flags: DISABLE };
            unsafe { sigaltstack(&none, std::ptr::null_mut()) };
        }
    }

    extern "C" fn out_of_stack(_signal: i32) {
        let page = crate::web::opened_parts().map_or(["", "", "", ""], |[method, path]| [method, " ", path, ": "]);
        unsafe {
            for part in page.map(str::as_bytes).into_iter().chain([MESSAGE]) {
                write(2, part.as_ptr(), part.len());
            }
            _exit(1);
        }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn rt_start(count: i64, words: *const *const c_char) {
        prepare();
        let word = |i: usize| unsafe { CStr::from_ptr(*words.add(i)) }.to_string_lossy().into_owned();
        // The first one is the name of the program itself.
        let _ = ARGS.set((1..count as usize).map(word).collect());
        std::mem::forget(Spare::new());
        let action = action(out_of_stack);
        unsafe {
            sigaction(SIGSEGV, &action, std::ptr::null_mut());
            sigaction(SIGBUS, &action, std::ptr::null_mut());
        }
    }
}

#[cfg(windows)]
mod system {
    use super::{ARGS, MESSAGE, prepare};
    use std::ffi::c_void;

    #[repr(C)]
    struct Exception {
        code: u32,
    }

    #[repr(C)]
    struct ExceptionPointers {
        exception: *const Exception,
        context: *const c_void,
    }

    const STACK_OVERFLOW: u32 = 0xC000_00FD;
    const STANDARD_ERROR: u32 = -12i32 as u32;

    unsafe extern "system" {
        fn AddVectoredExceptionHandler(first: u32, handler: extern "system" fn(*const ExceptionPointers) -> i32) -> *mut c_void;
        fn SetThreadStackGuarantee(size: *mut u32) -> i32;
        fn GetStdHandle(which: u32) -> *mut c_void;
        fn WriteFile(file: *mut c_void, buffer: *const u8, length: u32, written: *mut u32, overlapped: *mut c_void) -> i32;
        fn ExitProcess(status: u32) -> !;
    }

    unsafe extern "C" {
        fn main(count: i32, words: *const c_void) -> i32;
    }

    extern "system" fn out_of_stack(info: *const ExceptionPointers) -> i32 {
        unsafe {
            if (*(*info).exception).code == STACK_OVERFLOW {
                let mut written = 0;
                let error = GetStdHandle(STANDARD_ERROR);
                let page = crate::web::opened_parts().map_or(["", "", "", ""], |[method, path]| [method, " ", path, ": "]);
                for part in page.map(str::as_bytes).into_iter().chain([MESSAGE]) {
                    WriteFile(error, part.as_ptr(), part.len() as u32, &mut written, std::ptr::null_mut());
                }
                ExitProcess(1);
            }
        }
        0 // not ours: let Windows deal with it
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn rt_start(_count: i64, _words: *const c_void) {
        prepare();
        let words = std::env::args_os().skip(1);
        let _ = ARGS.set(words.map(|word| word.to_string_lossy().into_owned()).collect());
        Spare::new();
        unsafe { AddVectoredExceptionHandler(1, out_of_stack) };
    }

    /// Windows has nothing of the kind.
    pub fn ignore_hang_ups() {}
    pub fn allow_many_files() {}

    /// Some stack that is kept back for saying that a thread's own is full.
    pub struct Spare;

    impl Spare {
        pub fn new() -> Spare {
            let mut size = 64 * 1024;
            unsafe { SetThreadStackGuarantee(&mut size) };
            Spare
        }
    }

    /// Where Windows starts the program.
    #[unsafe(no_mangle)]
    pub extern "system" fn rt_windows_start() -> ! {
        unsafe { ExitProcess(main(0, std::ptr::null()) as u32) }
    }

    /// How Windows is told about variables that each thread has its own copy
    /// of. A C toolchain normally brings this. The linker sorts the pieces of
    /// a section by the letters after "$", so these mark its start and end.
    mod thread_variables {
        #[repr(C)]
        pub struct Directory {
            start: *const u8,
            end: *const u8,
            index: *const u32,
            callbacks: *const usize,
            zero_fill: u32,
            flags: u32,
        }

        unsafe impl Sync for Directory {}

        // Changeable and visible from outside, or the compiler would make them
        // read-only. The linker keeps read-only pieces apart from the variables,
        // and then these would mark an empty space.
        #[unsafe(link_section = ".tls")]
        #[unsafe(no_mangle)]
        pub static mut _tls_start: u8 = 0;
        #[unsafe(link_section = ".tls$ZZZ")]
        #[unsafe(no_mangle)]
        pub static mut _tls_end: u8 = 0;
        #[unsafe(link_section = ".CRT$XLA")]
        static FIRST_CALLBACK: usize = 0;
        #[unsafe(link_section = ".CRT$XLZ")]
        #[used]
        static LAST_CALLBACK: usize = 0;

        /// Windows writes this program's number here when it loads it.
        #[unsafe(no_mangle)]
        pub static mut _tls_index: u32 = 0;

        #[unsafe(no_mangle)]
        #[used]
        pub static _tls_used: Directory = Directory {
            start: &raw const _tls_start,
            end: &raw const _tls_end,
            index: &raw const _tls_index,
            callbacks: (&raw const FIRST_CALLBACK).wrapping_add(1),
            zero_fill: 0,
            flags: 0,
        };
    }

    /// Drop what follows the decimal point. Newer versions of Rust ask for this
    /// by name, and the C library that every Windows has does not include it.
    #[unsafe(no_mangle)]
    extern "C" fn trunc(value: f64) -> f64 {
        let bits = value.to_bits();
        let whole_bits = (bits >> 52 & 0x7ff) as i32 - 1023;
        match whole_bits {
            ..0 => f64::from_bits(bits & 1 << 63),
            0..52 => f64::from_bits(bits & !(u64::MAX >> 12 >> whole_bits)),
            _ => value,
        }
    }

    /// Rust's library asks to be told when the program ends, to tidy up memory
    /// that Windows takes back anyway.
    #[unsafe(no_mangle)]
    extern "C" fn atexit(_run: extern "C" fn()) -> i32 {
        0
    }

    /// Rust's library mentions these for unwinding after a panic. The runtime
    /// is built to stop at once instead, so they are never called.
    macro_rules! never_called {
        ($($name:ident)*) => {
            $(#[unsafe(no_mangle)]
            extern "C" fn $name() -> ! {
                unsafe { ExitProcess(3) }
            })*
        };
    }
    never_called!(_GCC_specific_handler _Unwind_GetDataRelBase _Unwind_GetIPInfo _Unwind_GetLanguageSpecificData
        _Unwind_GetRegionStart _Unwind_GetTextRelBase _Unwind_Resume _Unwind_SetGR _Unwind_SetIP _Unwind_RaiseException
        _Unwind_DeleteException _Unwind_Backtrace _Unwind_GetIP _Unwind_GetCFA _Unwind_FindEnclosingFunction);
}
