//! The small library every Ritsu program is linked with.
//!
//! Functions taking pointers are only ever called by code the compiler made.
#![allow(clippy::missing_safety_doc)]

/// Print something for the program. If it serves tools, its normal output is
/// for the AI app alone, and everything else goes to the error output.
macro_rules! say {
    ($($what:tt)*) => {
        if crate::parallel::is_piece() {
            crate::parallel::say(format_args!($($what)*));
        } else if crate::serve::is_serving() {
            let _ = std::io::Write::write_fmt(&mut std::io::stderr(), format_args!($($what)*));
        } else if !crate::web::visit().is_null() {
            crate::web::say(format!($($what)*).as_bytes());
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
mod parallel;
mod pool;
mod serve;
mod sqlite;
mod start;
mod testing;
mod tools;
mod values;
mod web;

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
    parallel::show();
}

/// Show what was printed so far, even if its line has not ended yet.
fn flush() {
    parallel::show();
    web::show();
    let _ = std::io::Write::flush(&mut std::io::stdout());
}

/// Stop the program, or only the "try" or the tool that is running right now.
fn fail(line: i64, what: impl Into<String>) -> ! {
    // Handed over, because nothing in here is freed if a "try" catches this.
    let what = what.into();
    if !guard::is_quiet() {
        explain(line, &what);
    }
    guard::failed(line, what);
    std::process::exit(1);
}

/// A result, or the end of the program with the reason why there is none.
/// Whatever was needed for it must be gone by now.
fn or_fail<T>(result: Result<T, String>, line: i64) -> T {
    match result {
        Ok(value) => value,
        Err(why) => fail(line, why),
    }
}

/// Tell whoever runs the program. If nobody is there any more to read this, the
/// program goes on all the same.
fn complain(what: &str) {
    let _ = std::io::Write::write_all(&mut std::io::stderr(), format!("{what}\n").as_bytes());
}

/// "ritsu run" says where the source is, so that the line can be shown too, or
/// that an agent is reading.
fn explain(line: i64, what: &str) {
    flush();
    // Some of it can come from a visitor or an AI model.
    let what = values::visible(what);
    let page = web::opened();
    if for_agent() {
        let page = page.map_or(String::new(), |page| page + " ");
        complain(&format!("{page}{} {what}", place(line)));
    } else {
        let page = page.map_or(String::new(), |page| page + ", ");
        // All at once, because two pages can fail at the same time.
        let source = source_line(line).map_or(String::new(), |text| format!("\n  {text}"));
        complain(&format!("{page}{}: {what}{source}", place(line)));
    }
}

/// Whether everything has to be said in as few words as possible.
fn for_agent() -> bool {
    std::env::var_os("RITSU_AGENT").is_some()
}

/// The names of the files the program was made of, if there is more than one.
static FILES: std::sync::OnceLock<Vec<&'static str>> = std::sync::OnceLock::new();

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_files(names: *const values::Str) {
    let _ = FILES.set(unsafe { values::text(names) }.lines().collect());
}

/// The file a line is in if that is not the first one, and its number there.
/// Must match src/files.rs.
fn file_and_line(line: i64) -> (Option<&'static str>, usize) {
    let file = FILES.get().filter(|_| line >> 32 > 0).and_then(|names| names.get((line >> 32) as usize));
    (file.copied(), line as u32 as usize)
}

/// Where a line is, for messages.
fn place(line: i64) -> String {
    match (file_and_line(line), for_agent()) {
        ((None, line), true) => format!("{line}"),
        ((None, line), false) => format!("line {line}"),
        ((Some(file), line), true) => format!("{file}:{line}"),
        ((Some(file), line), false) => format!("{file}, line {line}"),
    }
}

fn source_line(line: i64) -> Option<String> {
    let mut path = std::path::PathBuf::from(std::env::var_os("RITSU_SOURCE")?);
    let (file, line) = file_and_line(line);
    if let Some(file) = file {
        path.set_file_name(file);
    }
    let source = std::fs::read_to_string(path).ok()?;
    source.lines().nth(line.checked_sub(1)?).map(str::to_string)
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
pub extern "C" fn rt_fail_shift(line: i64) -> ! {
    fail(line, "bits can't be moved by less than 0 places")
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
