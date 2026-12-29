//! The small library every Ritsu program is linked with.
//!
//! Functions taking pointers are only ever called by code the compiler made.
#![allow(clippy::missing_safety_doc)]

/// Print something for the program. If it serves tools, its normal output is
/// for the AI app alone, and everything else goes to the error output.
macro_rules! say {
    ($($what:tt)*) => {
        if crate::serve::is_serving() {
            let _ = std::io::Write::write_fmt(&mut std::io::stderr(), format_args!($($what)*));
        } else {
            print!($($what)*);
        }
    };
}

mod agent;
mod dict;
mod guard;
mod http;
mod json;
mod mix;
mod numbers;
mod outside;
mod pool;
mod serve;
mod start;
mod tools;
mod values;

#[unsafe(no_mangle)]
pub extern "C" fn rt_print_int(value: i64) {
    say!("{value}");
}

#[unsafe(no_mangle)]
pub extern "C" fn rt_print_float(value: f64) {
    say!("{value:?}");
}

#[unsafe(no_mangle)]
pub extern "C" fn rt_print_bool(value: u8) {
    say!("{}", if value != 0 { "True" } else { "False" });
}

#[unsafe(no_mangle)]
pub extern "C" fn rt_print_space() {
    say!(" ");
}

#[unsafe(no_mangle)]
pub extern "C" fn rt_print_line() {
    say!("\n");
}

/// Show what was printed so far, even if its line has not ended yet.
fn flush() {
    let _ = std::io::Write::flush(&mut std::io::stdout());
}

/// Stop the program, or only the tool that an AI model is using right now.
/// "ritsu run" says where the source is, so that the line
/// can be shown too, or that an agent is reading.
fn fail(line: i64, what: &str) -> ! {
    flush();
    if std::env::var_os("RITSU_AGENT").is_some() {
        eprintln!("{line} {what}");
    } else {
        eprintln!("line {line}: {what}");
        let source = std::env::var_os("RITSU_SOURCE").and_then(|path| std::fs::read_to_string(path).ok());
        if let Some(text) = source.as_deref().and_then(|s| s.lines().nth(line as usize - 1)) {
            eprintln!("  {text}");
        }
    }
    guard::tool_failed(what);
    std::process::exit(1);
}

#[unsafe(no_mangle)]
pub extern "C" fn rt_fail_divide(line: i64) -> ! {
    fail(line, "division by zero")
}

#[unsafe(no_mangle)]
pub extern "C" fn rt_fail_overflow(line: i64) -> ! {
    fail(line, "the number is too big for an int")
}

#[unsafe(no_mangle)]
pub extern "C" fn rt_float_to_int(value: f64, line: i64) -> i64 {
    // i64::MIN is exactly representable; i64::MAX rounds up to 2^63.
    if value >= i64::MIN as f64 && value < i64::MAX as f64 {
        value as i64
    } else {
        fail(line, "this float does not fit in an int")
    }
}

/// Remainder with the sign of the divisor, as in Python.
#[unsafe(no_mangle)]
pub extern "C" fn rt_float_mod(a: f64, b: f64) -> f64 {
    let rest = a % b;
    if rest == 0.0 {
        0.0f64.copysign(b)
    } else if (rest < 0.0) != (b < 0.0) {
        rest + b
    } else {
        rest
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn rt_float_floor_div(a: f64, b: f64) -> f64 {
    // Already a whole number, give or take rounding.
    ((a - rt_float_mod(a, b)) / b + 0.5).floor()
}

/// A setting of the computer, or empty text if there is none with that name.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_env(name: *const values::Str) -> *mut values::Str {
    let name = unsafe { values::text(name) };
    // Asking for a name like "" or "a=b" is not allowed on every system.
    let known = !name.is_empty() && !name.contains(['=', '\0']);
    let value = known.then(|| std::env::var_os(name)).flatten().unwrap_or_default();
    values::new_text(&value.to_string_lossy())
}
