//! "ritsu test": running each test of a program and saying how it went.

use std::sync::atomic::{AtomicU64, Ordering};

use crate::guard::{self, Run, Way};
use crate::values::{Str, rt_finish, text};
use crate::{for_agent, place, source_line};

static PASSED: AtomicU64 = AtomicU64::new(0);
static FAILED: AtomicU64 = AtomicU64::new(0);

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_test(name: *const Str, test: Run) {
    let name = unsafe { text(name) };
    match unsafe { guard::run(test, std::ptr::null(), Way::Try) } {
        Ok(_) => {
            PASSED.fetch_add(1, Ordering::Relaxed);
            if !for_agent() {
                println!("ok      {name}");
            }
        }
        Err(failure) => {
            FAILED.fetch_add(1, Ordering::Relaxed);
            let guard::Failure { line, what, .. } = failure;
            if for_agent() {
                println!("failed {name}: {} {what}", place(line));
                return;
            }
            println!("failed  {name}\n        {}: {what}", place(line));
            if let Some(text) = source_line(line) {
                println!("          {}", text.trim_start());
            }
        }
    }
}

/// Gives back what the program says to the system: 0 if every test passed.
#[unsafe(no_mangle)]
pub extern "C" fn rt_tests_done() -> i64 {
    let (passed, failed) = (PASSED.load(Ordering::Relaxed), FAILED.load(Ordering::Relaxed));
    let gap = if for_agent() { "" } else { "\n" };
    let failures = if failed > 0 { format!(", {failed} failed") } else { String::new() };
    println!("{gap}{passed} passed{failures}");
    rt_finish();
    i64::from(failed > 0)
}
