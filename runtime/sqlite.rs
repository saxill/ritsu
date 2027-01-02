//! SQLite, which is built into every program that asks for it. A connection is
//! made for each call and closed after it, so lines that run at the same time
//! do not share one, and nothing is left half done.

use crate::or_fail;
use crate::values::{List, Str, items, new_text, text};
use crate::web::use_file;

#[cfg(without_sqlite)]
const NONE: &str = "this copy of ritsu was made without SQLite for this kind of computer";

macro_rules! entry {
    ($name:ident, $values:ty, $result:ty, |$path:ident, $sql:ident, $with:ident| $body:expr) => {
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn $name(path: *const Str, sql: *const Str, values: *const $values, line: i64) -> $result {
            let ($path, $sql, $with) = unsafe { (text(path), sql, values) };
            #[cfg(not(without_sqlite))]
            let done = use_file($path).and_then(|()| $body);
            #[cfg(without_sqlite)]
            let done: Result<_, String> = {
                let _ = ($sql, $with, use_file($path));
                Err(NONE.to_string())
            };
            or_fail(done, line)
        }
    };
}

// SQLite asks whether a number is below zero; Windows's own library has no
// function by this name.
#[cfg(all(windows, not(without_sqlite)))]
#[unsafe(no_mangle)]
extern "C" fn __signbit(number: f64) -> i32 {
    number.is_sign_negative() as i32
}

#[cfg(not(without_sqlite))]
unsafe fn texts<'a>(list: *const List) -> Vec<&'a str> {
    unsafe { items(list) }.iter().map(|&word| unsafe { text(word as *const Str) }).collect()
}

entry!(rt_sqlite_query, List, *mut Str, |path, sql, with| unsafe { real::query(path, text(sql), &texts(with)) }.map(|json| new_text(&json)));

entry!(rt_sqlite_run, List, i64, |path, sql, with| unsafe { real::run(path, text(sql), &texts(with)) });

// Here "sql" is a list of statements, and "with" a list of the values of each.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_sqlite_together(path: *const Str, sql: *const List, values: *const List, line: i64) -> i64 {
    let path = unsafe { text(path) };
    #[cfg(not(without_sqlite))]
    let done = use_file(path).and_then(|()| unsafe {
        let with: Vec<Vec<&str>> = items(values).iter().map(|&word| texts(word as *const List)).collect();
        real::together(path, &texts(sql), &with)
    });
    #[cfg(without_sqlite)]
    let done: Result<i64, String> = {
        let _ = (sql, values, items, use_file(path), new_text);
        Err(NONE.to_string())
    };
    or_fail(done, line)
}

#[cfg(not(without_sqlite))]
mod real {
    use std::ffi::{CStr, CString, c_char, c_int, c_void};
    use std::fmt::Write;
    use std::ptr::{null, null_mut};

    #[repr(C)]
    struct Db([u8; 0]);
    #[repr(C)]
    struct Stmt([u8; 0]);
    type Authorizer = unsafe extern "C" fn(*mut c_void, c_int, *const c_char, *const c_char, *const c_char, *const c_char) -> c_int;

    unsafe extern "C" {
        fn sqlite3_open_v2(name: *const c_char, db: *mut *mut Db, flags: c_int, vfs: *const c_char) -> c_int;
        fn sqlite3_close(db: *mut Db) -> c_int;
        fn sqlite3_busy_timeout(db: *mut Db, ms: c_int) -> c_int;
        fn sqlite3_errmsg(db: *mut Db) -> *const c_char;
        fn sqlite3_set_authorizer(db: *mut Db, check: Option<Authorizer>, data: *mut c_void) -> c_int;
        fn sqlite3_prepare_v2(db: *mut Db, sql: *const u8, len: c_int, stmt: *mut *mut Stmt, rest: *mut *const u8) -> c_int;
        fn sqlite3_finalize(stmt: *mut Stmt) -> c_int;
        fn sqlite3_step(stmt: *mut Stmt) -> c_int;
        fn sqlite3_stmt_readonly(stmt: *mut Stmt) -> c_int;
        fn sqlite3_bind_parameter_count(stmt: *mut Stmt) -> c_int;
        fn sqlite3_bind_text(stmt: *mut Stmt, at: c_int, text: *const u8, len: c_int, free: isize) -> c_int;
        fn sqlite3_changes(db: *mut Db) -> c_int;
        fn sqlite3_total_changes(db: *mut Db) -> c_int;
        fn sqlite3_column_decltype(stmt: *mut Stmt, at: c_int) -> *const c_char;
        fn sqlite3_column_count(stmt: *mut Stmt) -> c_int;
        fn sqlite3_column_name(stmt: *mut Stmt, at: c_int) -> *const c_char;
        fn sqlite3_column_type(stmt: *mut Stmt, at: c_int) -> c_int;
        fn sqlite3_column_int64(stmt: *mut Stmt, at: c_int) -> i64;
        fn sqlite3_column_double(stmt: *mut Stmt, at: c_int) -> f64;
        fn sqlite3_column_text(stmt: *mut Stmt, at: c_int) -> *const u8;
        fn sqlite3_column_bytes(stmt: *mut Stmt, at: c_int) -> c_int;
    }

    const OK: c_int = 0;
    const ROW: c_int = 100;
    const DONE: c_int = 101;
    const READ_WRITE: c_int = 2;
    const CREATE: c_int = 4;

    struct Open {
        db: *mut Db,
        path: String,
        /// Whether a statement tried to begin or end a transaction.
        refused: Box<bool>,
    }

    impl Drop for Open {
        fn drop(&mut self) {
            // What was not committed is undone.
            unsafe { sqlite3_close(self.db) };
        }
    }

    unsafe extern "C" fn no_transactions(refused: *mut c_void, action: c_int, _: *const c_char, _: *const c_char, _: *const c_char, _: *const c_char) -> c_int {
        const TRANSACTION: c_int = 22;
        const SAVEPOINT: c_int = 32;
        if action == TRANSACTION || action == SAVEPOINT {
            unsafe { *refused.cast::<bool>() = true };
            1
        } else {
            OK
        }
    }

    struct Statement(*mut Stmt);

    impl Drop for Statement {
        fn drop(&mut self) {
            unsafe { sqlite3_finalize(self.0) };
        }
    }

    impl Open {
        fn new(path: &str, flags: c_int) -> Result<Open, String> {
            let name = CString::new(path).ok().filter(|_| !path.is_empty());
            let name = name.ok_or_else(|| format!("{path:?} is not the name of a database"))?;
            let mut open = Open { db: null_mut(), path: path.to_string(), refused: Box::new(false) };
            if unsafe { sqlite3_open_v2(name.as_ptr(), &mut open.db, flags, null()) } != OK {
                return Err(open.why());
            }
            unsafe { sqlite3_busy_timeout(open.db, 5000) };
            Ok(open)
        }

        fn why(&self) -> String {
            let said = unsafe { CStr::from_ptr(sqlite3_errmsg(self.db)) }.to_string_lossy();
            format!("database {:?}: {said}", self.path)
        }

        /// One of our own statements.
        fn order(&self, sql: &str) -> Result<(), String> {
            let statement = self.prepare(sql)?;
            match unsafe { sqlite3_step(statement.0) } {
                DONE | ROW => Ok(()),
                _ => Err(self.why()),
            }
        }

        fn prepare(&self, sql: &str) -> Result<Statement, String> {
            let len = c_int::try_from(sql.len()).map_err(|_| "the SQL is too long")?;
            // SQLite stops reading there, and would leave out what follows.
            if sql.contains('\0') {
                return Err("the SQL holds a zero byte".into());
            }
            let (mut first, mut second) = (Statement(null_mut()), Statement(null_mut()));
            let mut rest = null();
            if unsafe { sqlite3_prepare_v2(self.db, sql.as_ptr(), len, &mut first.0, &mut rest) } != OK {
                return Err(self.why());
            }
            // Only blanks and remarks may follow.
            let left = len - unsafe { rest.offset_from(sql.as_ptr()) } as c_int;
            if unsafe { sqlite3_prepare_v2(self.db, rest, left, &mut second.0, null_mut()) } != OK || !second.0.is_null() {
                return Err("give one statement at a time; sqlite.together takes several".into());
            }
            if first.0.is_null() {
                return Err("there is no SQL statement here".into());
            }
            Ok(first)
        }

        /// A statement of the program's, with its values in place.
        fn ready(&mut self, sql: &str, values: &[&str]) -> Result<Statement, String> {
            let refused: *mut bool = &mut *self.refused;
            unsafe { sqlite3_set_authorizer(self.db, Some(no_transactions), refused.cast()) };
            let statement = self.prepare(sql);
            unsafe { sqlite3_set_authorizer(self.db, None, null_mut()) };
            if *self.refused {
                return Err("\"begin\", \"commit\" and the like have no use here: sqlite.together does several statements as one".into());
            }
            let statement = statement?;
            let wanted = unsafe { sqlite3_bind_parameter_count(statement.0) } as usize;
            if wanted != values.len() {
                return Err(format!("the SQL has {wanted} \"?\" but {} values were given", values.len()));
            }
            for (at, value) in values.iter().enumerate() {
                let len = c_int::try_from(value.len()).map_err(|_| "a value is too long")?;
                // -1: SQLite makes a copy of its own.
                if unsafe { sqlite3_bind_text(statement.0, at as c_int + 1, value.as_ptr(), len, -1) } != OK {
                    return Err(self.why());
                }
            }
            Ok(statement)
        }

        fn finish(&mut self, sql: &str, values: &[&str]) -> Result<i64, String> {
            let statement = self.ready(sql, values)?;
            // Some statements, like "create table", leave the last one's count behind.
            let before = unsafe { sqlite3_total_changes(self.db) };
            loop {
                match unsafe { sqlite3_step(statement.0) } {
                    ROW => {}
                    DONE => break,
                    _ => return Err(self.why()),
                }
            }
            let changed = unsafe { sqlite3_total_changes(self.db) } != before;
            Ok(if changed { unsafe { sqlite3_changes(self.db) }.into() } else { 0 })
        }
    }

    /// How many rows were changed.
    pub unsafe fn run(path: &str, sql: &str, values: &[&str]) -> Result<i64, String> {
        Open::new(path, READ_WRITE | CREATE)?.finish(sql, values)
    }

    pub unsafe fn together(path: &str, sql: &[&str], values: &[Vec<&str>]) -> Result<i64, String> {
        if sql.len() != values.len() {
            return Err(format!("there are {} statements but {} lists of values", sql.len(), values.len()));
        }
        let mut open = Open::new(path, READ_WRITE | CREATE)?;
        open.order("begin immediate")?;
        let mut changed = 0;
        for (sql, values) in sql.iter().zip(values) {
            changed += open.finish(sql, values)?;
        }
        open.order("commit")?;
        Ok(changed)
    }

    /// The rows as JSON: a list with a group for each.
    pub unsafe fn query(path: &str, sql: &str, values: &[&str]) -> Result<String, String> {
        let mut open = Open::new(path, READ_WRITE)?;
        let statement = open.ready(sql, values)?;
        if unsafe { sqlite3_stmt_readonly(statement.0) } == 0 {
            return Err("sqlite.query only reads; use sqlite.run to change a database".into());
        }
        let stmt = statement.0;
        let mut names: Vec<String> = Vec::new();
        for at in 0..unsafe { sqlite3_column_count(stmt) } {
            let name = unsafe { CStr::from_ptr(sqlite3_column_name(stmt, at)) }.to_string_lossy().into_owned();
            let mut quoted = String::new();
            quote(&name, &mut quoted);
            if names.contains(&quoted) {
                return Err(format!("two columns are called {quoted}; rename one with \"as\""));
            }
            names.push(quoted);
        }
        let mut out = String::from("[");
        loop {
            match unsafe { sqlite3_step(stmt) } {
                ROW => {}
                DONE => break,
                _ => return Err(open.why()),
            }
            out.push_str(if out.len() > 1 { ",{" } else { "{" });
            for (at, name) in names.iter().enumerate() {
                if at > 0 {
                    out.push(',');
                }
                out.push_str(name);
                out.push(':');
                unsafe { value(stmt, at as c_int, name, &mut out)? };
            }
            out.push('}');
        }
        out.push(']');
        Ok(out)
    }

    unsafe fn value(stmt: *mut Stmt, at: c_int, name: &str, out: &mut String) -> Result<(), String> {
        unsafe {
            // SQLite has no bool of its own; a column can be called one.
            let called = sqlite3_column_decltype(stmt, at);
            if !called.is_null() && CStr::from_ptr(called).to_bytes().to_ascii_lowercase().starts_with(b"bool") {
                let held = sqlite3_column_text(stmt, at);
                if !held.is_null() {
                    match std::slice::from_raw_parts(held, sqlite3_column_bytes(stmt, at) as usize) {
                        b"1" | b"True" | b"true" => return Ok(out.push_str("true")),
                        b"0" | b"False" | b"false" => return Ok(out.push_str("false")),
                        _ => {}
                    }
                }
            }
            match sqlite3_column_type(stmt, at) {
                1 => write!(out, "{}", sqlite3_column_int64(stmt, at)).map_err(|e| e.to_string())?,
                2 => {
                    let number = sqlite3_column_double(stmt, at);
                    if !number.is_finite() {
                        return Err(format!("{name} is not a number that can be written"));
                    }
                    write!(out, "{number:?}").map_err(|e| e.to_string())?;
                }
                3 => {
                    let start = sqlite3_column_text(stmt, at);
                    let bytes = std::slice::from_raw_parts(start, sqlite3_column_bytes(stmt, at) as usize);
                    quote(std::str::from_utf8(bytes).map_err(|_| format!("{name} holds text that is not UTF-8"))?, out);
                }
                4 => return Err(format!("{name} holds bytes, not text; select hex(...) of it")),
                _ => out.push_str("null"),
            }
        }
        Ok(())
    }

    fn quote(text: &str, out: &mut String) {
        out.push('"');
        for c in text.chars() {
            match c {
                '"' => out.push_str("\\\""),
                '\\' => out.push_str("\\\\"),
                '\n' => out.push_str("\\n"),
                '\r' => out.push_str("\\r"),
                '\t' => out.push_str("\\t"),
                c if c < ' ' => {
                    let _ = write!(out, "\\u{:04x}", c as u32);
                }
                c => out.push(c),
            }
        }
        out.push('"');
    }
}
