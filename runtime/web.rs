//! Answering on the web: "page", "post" and "serve on". This is HTTP/1.1 with
//! a thread for each connection. Anything a visitor sends may be a trick, so
//! whatever is not exactly as it should be is refused.
//!
//! Pages that change files run one at a time, and those that read files not
//! while one of them does. A page that waits for an AI model, another site or
//! the clock lets others go on, but not with the files it has used so far. So
//! nobody who writes a page has to think about two visitors at once. The
//! compiler finds out which pages do what (src/pages.rs).

use std::borrow::Cow;
use std::cell::Cell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt::Write as _;
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::ptr::null;
use std::sync::atomic::{AtomicU16, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::guard::{self, End, Way};
use crate::json::{self, Json, write_text};
use crate::tools::{Agent, Tool};
use crate::values::{self, Kind, List, Str, items, new_text, text};
use crate::{complain, fail, http, or_fail, outside, parallel, pool, start};

/// How many visitors are answered at the same time.
const MOST_CONNECTIONS: usize = 128;
/// As much stack as the program's first thread has.
const STACK: usize = 64 * 1024 * 1024;
/// How long someone may say nothing before their next request.
const IDLE: Duration = Duration::from_secs(8);
/// How long the start of a request may take to arrive, and what follows it.
const HEAD: Duration = Duration::from_secs(10);
const BODY: Duration = Duration::from_secs(60);
/// How long someone may take nothing of an answer.
const SEND: Duration = Duration::from_secs(30);
/// Once others have to wait for a place, a visitor gets this long to send or
/// take something, and more only if they are not slower than this many bytes
/// per second.
const PATIENCE: Duration = Duration::from_secs(10);
const SLOWEST: u64 = 50_000;
/// How often to look whether others have to wait. Windows does not say how
/// much was sent before the time was up, so nothing can go on after that.
const TICK: Duration = Duration::from_secs(if cfg!(windows) { 3600 } else { 1 });
const BIGGEST_HEAD: usize = 64 * 1024;
const MOST_HEADERS: usize = 100;
const BIGGEST_BODY: usize = 10 * 1024 * 1024;
/// How many fields a form can have, of those that the page knows.
const MOST_FIELDS: usize = 10_000;
/// Files up to this size are read at once, while no page can change them.
const SMALL_FILE: u64 = 4 * 1024 * 1024;

type Headers = Vec<(String, String)>;

/// What a visitor gets.
pub struct Reply {
    status: u16,
    kind: String,
    headers: Headers,
    body: Body,
}

enum Body {
    Bytes(Vec<u8>),
    /// A part of a file: where it starts and how long it is.
    File(File, u64, u64),
}

impl Reply {
    fn text(status: u16, what: impl Into<String>) -> Reply {
        Reply { status, kind: TEXT.into(), headers: Vec::new(), body: Body::Bytes(what.into().into_bytes()) }
    }

    fn with(mut self, name: &str, value: impl Into<String>) -> Reply {
        self.headers.push((name.into(), value.into()));
        self
    }

    /// For an AI model whose tool ended a page.
    pub fn words(&self) -> String {
        let said = match &self.body {
            Body::Bytes(bytes) => String::from_utf8_lossy(bytes).into_owned(),
            Body::File(..) => "a file".into(),
        };
        format!("this ended with {} {said}", self.status)
    }
}

const TEXT: &str = "text/plain; charset=utf-8";
const HTML: &str = "text/html; charset=utf-8";
const JSON: &str = "application/json";

fn words(status: u16) -> &'static str {
    match status {
        200 => "OK",
        201 => "Created",
        202 => "Accepted",
        203 => "Non-Authoritative Information",
        204 => "No Content",
        205 => "Reset Content",
        206 => "Partial Content",
        300 => "Multiple Choices",
        301 => "Moved Permanently",
        302 => "Found",
        303 => "See Other",
        304 => "Not Modified",
        307 => "Temporary Redirect",
        308 => "Permanent Redirect",
        400 => "Bad Request",
        401 => "Unauthorized",
        402 => "Payment Required",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        406 => "Not Acceptable",
        407 => "Proxy Authentication Required",
        408 => "Request Timeout",
        409 => "Conflict",
        410 => "Gone",
        411 => "Length Required",
        412 => "Precondition Failed",
        413 => "Content Too Large",
        414 => "URI Too Long",
        415 => "Unsupported Media Type",
        416 => "Range Not Satisfiable",
        417 => "Expectation Failed",
        418 => "I'm a Teapot",
        421 => "Misdirected Request",
        422 => "Unprocessable Content",
        423 => "Locked",
        424 => "Failed Dependency",
        425 => "Too Early",
        426 => "Upgrade Required",
        428 => "Precondition Required",
        429 => "Too Many Requests",
        431 => "Request Header Fields Too Large",
        451 => "Unavailable For Legal Reasons",
        500 => "Internal Server Error",
        501 => "Not Implemented",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        505 => "HTTP Version Not Supported",
        507 => "Insufficient Storage",
        511 => "Network Authentication Required",
        200..300 => "Done",
        300..400 => "Look Elsewhere",
        400..500 => "Request Not Accepted",
        _ => "Something Went Wrong",
    }
}

// ---- the page that is being made

/// Someone opening a page, for as long as the page runs.
pub struct Visit {
    method: String,
    /// Without what follows "?", which can hold a secret.
    path: String,
    headers: Headers,
    body: Vec<u8>,
    more: Mutex<More>,
    /// What the page has printed that was not shown yet.
    said: Mutex<Vec<u8>>,
    /// Its place at the gate, if it has anything to do with files.
    turn: Option<u64>,
}

/// What a page says besides what it gives back.
#[derive(Default)]
struct More {
    status: Option<u16>,
    headers: Headers,
    /// The name of each cookie, and all that is said about it.
    cookies: Headers,
}

/// One thing that a page says besides what it gives back.
pub enum Change {
    Status(u16),
    Header(String, String),
    /// The name, and all that is said about it.
    Cookie(String, String),
}

/// Remember this for the page that is running. What pieces of parallel work
/// say is kept until all are done, so that it counts in their order.
pub fn change(what: Change) {
    let Some(what) = parallel::keep(what) else { return };
    let Some(visit) = current() else { return };
    let mut more = lock(&visit.more);
    match what {
        Change::Status(status) => more.status = Some(status),
        Change::Header(name, value) => {
            // Every cookie has a header of its own.
            if !name.eq_ignore_ascii_case("set-cookie") {
                more.headers.retain(|(known, _)| !known.eq_ignore_ascii_case(&name));
            }
            more.headers.push((name, value));
        }
        Change::Cookie(name, about) => {
            more.cookies.retain(|(known, _)| *known != name);
            more.cookies.push((name, about));
        }
    }
}

thread_local! {
    /// The page this thread is working for, if it is for one.
    static VISIT: Cell<*const Visit> = const { Cell::new(null()) };
}

fn lock<T>(what: &Mutex<T>) -> MutexGuard<'_, T> {
    what.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The page this thread works for. "parallel" hands it on to its helpers.
pub fn visit() -> *const Visit {
    VISIT.get()
}

fn current<'a>() -> Option<&'a Visit> {
    unsafe { VISIT.get().as_ref() }
}

/// Work for a page until this is dropped.
pub struct Working {
    before: *const Visit,
}

pub fn work_for(visit: *const Visit) -> Working {
    let before = VISIT.replace(visit);
    if let Some(turn) = current().and_then(|visit| visit.turn) {
        GATE.enter(turn);
    }
    Working { before }
}

impl Drop for Working {
    fn drop(&mut self) {
        if let Some(turn) = current().and_then(|visit| visit.turn) {
            GATE.leave(turn, false);
        }
        VISIT.set(self.before);
    }
}

/// This thread waits for something outside the program until this is dropped,
/// so that other pages can go on.
pub struct Resting(Option<u64>);

pub fn rest() -> Resting {
    let turn = current().and_then(|visit| visit.turn);
    turn.inspect(|turn| GATE.leave(*turn, true));
    Resting(turn)
}

impl Drop for Resting {
    fn drop(&mut self) {
        self.0.inspect(|turn| GATE.go_on(*turn));
    }
}

/// This thread waits for others that work for the same page. The page keeps
/// its turn unless all of those rest.
pub struct Helped(Option<u64>);

pub fn wait_for_helpers() -> Helped {
    let turn = current().and_then(|visit| visit.turn);
    turn.inspect(|turn| GATE.leave(*turn, false));
    Helped(turn)
}

impl Drop for Helped {
    fn drop(&mut self) {
        self.0.inspect(|turn| GATE.enter(*turn));
    }
}

/// The program is about to look at a file or to change it. If it does so for
/// a page, and another one has used the file and is not done with it, this
/// waits for that page.
pub fn use_file(path: &str) -> Result<(), String> {
    match current().and_then(|visit| visit.turn) {
        Some(turn) => GATE.use_file(turn, path),
        None => Ok(()),
    }
}

/// The same name for a file however the program writes it.
fn file_name(path: &str) -> String {
    let path = Path::new(path);
    let folder = path.parent().filter(|folder| !folder.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let whole = match (std::fs::canonicalize(folder), path.file_name()) {
        (Ok(folder), Some(name)) => folder.join(name),
        _ => std::path::absolute(path).unwrap_or(path.into()),
    };
    // On some systems "A" and "a" are the same file.
    whole.to_string_lossy().to_lowercase()
}

/// Print something for a page. Gives false if none is running.
pub fn say(what: &[u8]) -> bool {
    current().inspect(|visit| lock(&visit.said).extend_from_slice(what)).is_some()
}

/// Show what the page has printed so far.
pub fn show() {
    if let Some(visit) = current() {
        let said = std::mem::take(&mut *lock(&visit.said));
        if !said.is_empty() {
            let mut out = io::stdout().lock();
            let _ = out.write_all(&said).and_then(|()| out.flush());
        }
    }
}

/// The page that is running, for messages.
pub fn opened() -> Option<String> {
    opened_parts().map(|[method, path]| format!("{method} {path}"))
}

/// The same without needing any memory, for when there is none.
pub fn opened_parts<'a>() -> Option<[&'a str; 2]> {
    current().map(|visit| [visit.method.as_str(), visit.path.as_str()])
}

// ---- one page at a time

/// Lets pages at files: one that changes them, or any number that only read.
/// They come in the order in which they asked.
struct Gate {
    state: Mutex<Inside>,
    changed: Condvar,
}

struct Inside {
    waiting: VecDeque<u64>,
    pages: Option<HashMap<u64, Turn>>,
    readers: usize,
    writers: usize,
}

struct Turn {
    changes: bool,
    /// How many threads are working for the page and not waiting for something else.
    working: usize,
    /// How many wait for something outside the program, or for another page.
    resting: usize,
    is_inside: bool,
    /// The files it has used so far, if it changes any.
    files: HashSet<String>,
    /// The pages that its threads wait for.
    wants: Vec<u64>,
}

static GATE: Gate = Gate {
    state: Mutex::new(Inside { waiting: VecDeque::new(), pages: None, readers: 0, writers: 0 }),
    changed: Condvar::new(),
};

impl Gate {
    fn add(&self, changes: bool) -> u64 {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let turn = NEXT.fetch_add(1, Ordering::Relaxed);
        lock(&self.state).pages.get_or_insert_default().insert(turn, Turn { changes, working: 0, resting: 0, is_inside: false, files: HashSet::new(), wants: Vec::new() });
        turn
    }

    /// The page is done.
    fn remove(&self, turn: u64) {
        let mut state = lock(&self.state);
        state.let_out(turn);
        state.pages.get_or_insert_default().remove(&turn);
        self.changed.notify_all();
    }

    /// A thread starts to work for a page.
    fn enter(&self, turn: u64) {
        drop(self.let_in(lock(&self.state), turn));
    }

    /// A thread goes on after resting.
    fn go_on(&self, turn: u64) {
        let mut state = lock(&self.state);
        state.page(turn).resting -= 1;
        drop(self.let_in(state, turn));
    }

    fn let_in<'a>(&'a self, mut state: MutexGuard<'a, Inside>, turn: u64) -> MutexGuard<'a, Inside> {
        let page = state.page(turn);
        page.working += 1;
        if !page.is_inside && !state.waiting.contains(&turn) {
            state.waiting.push_back(turn);
        }
        while !state.page(turn).is_inside {
            if state.may_enter(turn) {
                let changes = state.page(turn).changes;
                *(if changes { &mut state.writers } else { &mut state.readers }) += 1;
                state.page(turn).is_inside = true;
                state.waiting.retain(|other| *other != turn);
                self.changed.notify_all();
                return state;
            }
            state = self.changed.wait(state).unwrap_or_else(PoisonError::into_inner);
        }
        state
    }

    /// A thread stops working for a page, for good or until it has rested. If
    /// nobody is left and nobody rests, another thread is about to go on.
    fn leave(&self, turn: u64, rests: bool) {
        let mut state = lock(&self.state);
        let page = state.page(turn);
        page.working -= 1;
        page.resting += usize::from(rests);
        if page.working == 0 && page.resting > 0 {
            state.let_out(turn);
            self.changed.notify_all();
        }
    }

    fn use_file(&self, turn: u64, path: &str) -> Result<(), String> {
        let mut state = lock(&self.state);
        // One that only reads would see the same before the others are done.
        if !state.page(turn).changes {
            return Ok(());
        }
        let file = file_name(path);
        while let Some(other) = state.user_of(&file, turn) {
            if state.waits_for(other, turn) {
                return Err(format!("another visitor is changing {path:?} too, and waits for a file of this page"));
            }
            let page = state.page(turn);
            page.wants.push(other);
            page.working -= 1;
            page.resting += 1;
            if page.working == 0 {
                state.let_out(turn);
                self.changed.notify_all();
            }
            while state.user_of(&file, turn) == Some(other) {
                state = self.changed.wait(state).unwrap_or_else(PoisonError::into_inner);
            }
            let page = state.page(turn);
            page.resting -= 1;
            if let Some(at) = page.wants.iter().position(|page| *page == other) {
                page.wants.swap_remove(at);
            }
            state = self.let_in(state, turn);
        }
        state.page(turn).files.insert(file);
        Ok(())
    }

    /// Let others use the files that this page has used so far.
    fn let_go(&self, turn: u64) {
        lock(&self.state).page(turn).files.clear();
        self.changed.notify_all();
    }
}

impl Inside {
    fn page(&mut self, turn: u64) -> &mut Turn {
        self.pages.get_or_insert_default().get_mut(&turn).expect("a page stays here while it runs")
    }

    fn let_out(&mut self, turn: u64) {
        let page = self.page(turn);
        if std::mem::take(&mut page.is_inside) {
            let changes = page.changes;
            *(if changes { &mut self.writers } else { &mut self.readers }) -= 1;
        }
    }

    /// Another page that has used a file and is not done.
    fn user_of(&self, file: &str, turn: u64) -> Option<u64> {
        let mut pages = self.pages.iter().flatten().filter(|(other, _)| **other != turn);
        pages.find(|(_, page)| page.files.contains(file)).map(|(other, _)| *other)
    }

    /// Whether a page waits for another, or for one that waits for it.
    fn waits_for(&self, page: u64, other: u64) -> bool {
        let wants = self.pages.as_ref().and_then(|pages| pages.get(&page)).map_or(&[][..], |page| &page.wants);
        wants.iter().any(|wanted| *wanted == other || self.waits_for(*wanted, other))
    }

    fn may_enter(&mut self, turn: u64) -> bool {
        if self.writers > 0 {
            return false;
        }
        if self.page(turn).changes {
            return self.readers == 0 && self.waiting.front() == Some(&turn);
        }
        let before: Vec<u64> = self.waiting.iter().copied().take_while(|other| *other != turn).collect();
        before.into_iter().all(|other| !self.page(other).changes)
    }
}

// ---- called by pages

fn here<'a>(name: &str, line: i64) -> &'a Visit {
    match current() {
        Some(visit) => visit,
        None => fail(line, format!("http.{name} only works in a page")),
    }
}

/// End the page with this answer.
fn stop(reply: Reply, line: i64) -> ! {
    guard::stop(reply);
    fail(line, "this only works in a page")
}

/// `kind` says what `why` is: text, html or JSON. Must match src/check.rs.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_web_stop(status: i64, why: *const Str, kind: i64, line: i64) -> ! {
    here("stop", line);
    let status = right_status(status, line);
    let why = unsafe { text(why) };
    let mut reply = Reply::text(status, if why.is_empty() { words(status) } else { why });
    match kind {
        1 => reply.kind = HTML.into(),
        2 => reply.kind = JSON.into(),
        _ => {}
    }
    stop(reply, line)
}

fn right_status(status: i64, line: i64) -> u16 {
    match u16::try_from(status) {
        Ok(status @ 200..=599) => status,
        _ => fail(line, format!("{status} is not a status for an answer; use one like 200 or 404")),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_web_redirect(url: *const Str, line: i64) -> ! {
    here("redirect", line);
    let url = unsafe { text(url) };
    let mut to = String::new();
    for byte in url.trim().bytes() {
        match byte {
            b'!'..=b'~' => to.push(byte as char),
            _ => {
                let _ = write!(to, "%{byte:02X}");
            }
        }
    }
    if to.is_empty() {
        fail(line, "http.redirect needs an address to go to, like \"/\"");
    }
    stop(Reply::text(303, "").with("Location", to), line)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_web_header(name: *const Str, line: i64) -> *mut Str {
    let visit = here("header", line);
    new_text(&all(&visit.headers, unsafe { text(name) }).collect::<Vec<_>>().join(", "))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_web_cookie(name: *const Str, line: i64) -> *mut Str {
    let visit = here("cookie", line);
    let name = unsafe { text(name) };
    let found = all(&visit.headers, "cookie").flat_map(|line| line.split(';')).find_map(|cookie| {
        let (known, value) = cookie.split_once('=')?;
        (known.trim() == name).then(|| value.trim().trim_matches('"'))
    });
    new_text(&String::from_utf8_lossy(&http::unescape(found.unwrap_or_default())))
}

#[unsafe(no_mangle)]
pub extern "C" fn rt_web_body(line: i64) -> *mut Str {
    new_text(&String::from_utf8_lossy(&here("body", line).body))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_web_set_status(status: i64, line: i64) {
    here("set_status", line);
    change(Change::Status(right_status(status, line)));
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_web_set_header(name: *const Str, value: *const Str, line: i64) {
    here("set_header", line);
    let (name, value) = unsafe { (text(name), text(value).trim()) };
    if name.is_empty() || !name.bytes().all(is_name) {
        fail(line, format!("{name:?} is not the name of a header"));
    }
    if value.contains(|c: char| c.is_control() && c != '\t') {
        fail(line, "a header can't have a line break in it");
    }
    if ["content-length", "transfer-encoding", "connection", "date"].iter().any(|own| name.eq_ignore_ascii_case(own)) {
        fail(line, format!("the header {name} is always added for you"));
    }
    change(Change::Header(name.into(), value.into()));
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_web_set_cookie(name: *const Str, value: *const Str, days: f64, line: i64) {
    let visit = here("set_cookie", line);
    let (name, value) = unsafe { (text(name), text(value)) };
    if name.is_empty() || !name.bytes().all(is_name) {
        fail(line, format!("{name:?} can't be the name of a cookie; use letters, digits, - and _"));
    }
    if !(0.0..=36_500.0).contains(&days) {
        fail(line, format!("a cookie can't be kept for {days:?} days"));
    }
    let mut cookie = format!("{name}=");
    for byte in value.bytes() {
        match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => cookie.push(byte as char),
            _ => {
                let _ = write!(cookie, "%{byte:02X}");
            }
        }
    }
    if cookie.len() > 4000 {
        drop(cookie);
        fail(line, "this is too long for a cookie, which holds about 4000 letters; keep it in a file");
    }
    cookie += "; Path=/; HttpOnly; SameSite=Lax";
    if all(&visit.headers, "x-forwarded-proto").any(|kind| kind.eq_ignore_ascii_case("https")) {
        cookie += "; Secure";
    }
    if value.is_empty() {
        cookie += "; Max-Age=0";
    } else if days > 0.0 {
        let _ = write!(cookie, "; Max-Age={}", (days * 86_400.0) as i64);
    }
    change(Change::Cookie(name.into(), cookie));
}

/// Answer with a file, if it is really in this folder.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_web_file(folder: *const Str, name: *const Str, line: i64) -> ! {
    let visit = here("file", line);
    let reply = or_fail(unsafe { file(visit, text(folder), text(name)) }, line);
    stop(reply, line)
}

fn file(visit: &Visit, folder: &str, name: &str) -> Result<Reply, String> {
    let inside = std::fs::canonicalize(folder).map_err(|e| match e.kind() {
        io::ErrorKind::NotFound => format!("there is no folder {folder:?} to send files from"),
        _ => format!("could not look into {folder:?}: {}", outside::why(&e)),
    })?;
    let found = place_of(&inside, name).and_then(|path| {
        // Opening something else, such as a pipe, can take for ever.
        std::fs::metadata(&path).ok().filter(std::fs::Metadata::is_file)?;
        let file = File::open(&path).ok()?;
        let about = file.metadata().ok().filter(std::fs::Metadata::is_file)?;
        Some((path, file, about))
    });
    let Some((path, mut file, about)) = found else { return Ok(Reply::text(404, words(404))) };
    let length = about.len();
    let moment = about.modified().ok().and_then(|time| time.duration_since(UNIX_EPOCH).ok()).map_or(0, |since| since.as_nanos());
    let mark = format!("\"{length:x}-{moment:x}\"");
    // A page that has a status of its own, like 404, always sends the whole file.
    let is_usual = lock(&visit.more).status.is_none();
    let known = all(&visit.headers, "if-none-match").filter(|_| is_usual).flat_map(|marks| marks.split(','));
    if known.map(|known| known.trim().trim_start_matches("W/")).any(|known| known == mark || known == "*") {
        return Ok(Reply::text(304, "").with("ETag", mark));
    }
    let same = http::find(&visit.headers, "if-range").is_none_or(|known| known == mark);
    let asked = http::find(&visit.headers, "range").filter(|_| same && is_usual && visit.method == "GET").and_then(|range| part(range, length));
    let kind = path.extension().and_then(|e| e.to_str()).and_then(kind_of).unwrap_or("application/octet-stream");
    let (status, start, count) = match asked {
        None => (200, 0, length),
        Some(Some((start, count))) => (206, start, count),
        Some(None) => return Ok(Reply::text(416, words(416)).with("Content-Range", format!("bytes */{length}"))),
    };
    let body = if count <= SMALL_FILE {
        let mut bytes = Vec::new();
        let read = file.seek(SeekFrom::Start(start)).and_then(|_| (&mut file).take(count).read_to_end(&mut bytes));
        read.map_err(|e| format!("could not read {name:?}: {}", outside::why(&e)))?;
        Body::Bytes(bytes)
    } else {
        Body::File(file, start, count)
    };
    let mut reply = Reply { status, kind: kind.into(), headers: Vec::new(), body };
    if status == 206 {
        reply = reply.with("Content-Range", format!("bytes {start}-{}/{length}", start + count - 1));
    }
    Ok(reply.with("ETag", mark).with("Accept-Ranges", "bytes").with("Cache-Control", "no-cache"))
}

/// Where a file is that a visitor asks for, unless they should not have it.
fn place_of(folder: &Path, name: &str) -> Option<PathBuf> {
    let mut path = folder.to_path_buf();
    for part in name.split('/') {
        let is_odd = part.is_empty() || part.starts_with('.') || part.contains(['\\', '\0', ':']);
        // Windows leaves out what is at the end of a name, and has names for devices.
        let is_device = |part: &str| {
            let stem = part.split('.').next().unwrap_or_default().trim_end().to_ascii_lowercase();
            matches!(stem.as_str(), "con" | "prn" | "aux" | "nul" | "conin$" | "conout$")
                || (stem.starts_with("com") || stem.starts_with("lpt")) && stem.chars().count() == 4
        };
        if is_odd || cfg!(windows) && (part.ends_with(['.', ' ']) || is_device(part)) {
            return None;
        }
        path.push(part);
    }
    std::fs::canonicalize(path).ok().filter(|path| path.starts_with(folder))
}

/// The part of a file that is asked for: where it starts and how long it is.
/// None if this is not understood, and the whole file is sent. Some(None) if
/// there is no such part.
#[allow(clippy::option_option)]
fn part(range: &str, length: u64) -> Option<Option<(u64, u64)>> {
    let (first, last) = range.strip_prefix("bytes=")?.split_once('-')?;
    let number = |digits: &str| digits.bytes().all(|b| b.is_ascii_digit()).then(|| digits.parse::<u64>().ok()).flatten();
    if first.is_empty() {
        let count = number(last)?.min(length);
        return Some((count > 0).then(|| (length - count, count)));
    }
    let first = number(first)?;
    let last = if last.is_empty() { u64::MAX } else { number(last)? };
    if last < first {
        return None;
    }
    Some((first < length).then(|| (first, last.min(length - 1) - first + 1)))
}

fn kind_of(extension: &str) -> Option<&'static str> {
    Some(match extension.to_ascii_lowercase().as_str() {
        "html" | "htm" => HTML,
        "css" => "text/css; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "json" | "map" => JSON,
        "webmanifest" => "application/manifest+json",
        "txt" | "log" => TEXT,
        "md" => "text/markdown; charset=utf-8",
        "csv" => "text/csv; charset=utf-8",
        "xml" => "application/xml",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "bmp" => "image/bmp",
        "ico" => "image/x-icon",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "ogg" => "audio/ogg",
        "m4a" => "audio/mp4",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "mov" => "video/quicktime",
        "pdf" => "application/pdf",
        "zip" => "application/zip",
        "wasm" => "application/wasm",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        _ => return None,
    })
}

// ---- pieces of a page

/// Write a text so that a browser shows it and does nothing else with it.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_html_safe(from: *const Str) -> *mut Str {
    new_text(&safe(unsafe { text(from) }))
}

fn safe(from: &str) -> String {
    let mut out = String::with_capacity(from.len());
    for c in from.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

/// The same for the start of a link. One that a browser would run leads nowhere.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_html_link(from: *const Str) -> *mut Str {
    let link = unsafe { text(from) };
    // Browsers leave out spaces and the like before they look at a link.
    let clean: String = link.chars().filter(|c| *c > ' ').map(|c| c.to_ascii_lowercase()).collect();
    let start = clean.split(['/', '?', '#']).next().unwrap_or_default();
    let is_picture = ["png", "jpeg", "gif", "webp"].iter().any(|kind| clean.starts_with(&format!("data:image/{kind};")));
    let is_fine = start.split_once(':').is_none_or(|(kind, _)| matches!(kind, "http" | "https" | "mailto" | "tel")) || is_picture;
    new_text(&if is_fine { safe(link) } else { "#".into() })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_html_join(pieces: *const List) -> *mut Str {
    let mut out = String::new();
    for piece in unsafe { items(pieces) } {
        out.push_str(unsafe { text(*(*piece as *const *const Str)) });
    }
    new_text(&out)
}

// ---- finding the page

struct Site<'a> {
    routes: Vec<Route<'a>>,
    /// Only this computer can open it, so only its own names are right.
    is_local: bool,
}

// What the compiler describes never changes.
unsafe impl Sync for Site<'_> {}

struct Route<'a> {
    method: &'a str,
    parts: Vec<Part>,
    tool: &'a Tool,
    result: Form,
    /// The kind of text it gives back.
    kind: &'static str,
    /// Whether it reads files, or changes them.
    reads: bool,
    changes: bool,
}

#[derive(PartialEq)]
enum Form {
    Nothing,
    Text,
    Html,
    Json,
}

enum Part {
    Exact(String),
    /// Where in the inputs it goes, and what kind it is.
    One(usize, u64),
    Rest(usize),
}

impl<'a> Site<'a> {
    /// The compiler describes each page as a tool, in `check` in src/check.rs.
    fn new(pages: &'a Agent, is_local: bool) -> Site<'a> {
        let routes = pages.tools().iter().map(|tool| {
            let (method, path) = tool.name().split_once(' ').unwrap_or_default();
            let (result, touches) = tool.about().split_once(' ').unwrap_or_default();
            let parts: Vec<Part> = pieces(path).map(|part| Part::new(part, tool.input())).collect();
            let result = match result {
                "text" => Form::Text,
                "html" => Form::Html,
                "json" => Form::Json,
                _ => Form::Nothing,
            };
            // Only a name in the program counts here. One that a visitor makes
            // up would make a browser take any text for something else.
            let extension = match parts.last() {
                Some(Part::Exact(name)) => name.rsplit_once('.').map(|(_, extension)| extension),
                _ => None,
            };
            let kind = match result {
                Form::Html => HTML,
                Form::Json => JSON,
                _ => extension.and_then(kind_of).filter(|kind| *kind != HTML).unwrap_or(TEXT),
            };
            Route { method, parts, tool, result, kind, reads: touches != "0", changes: touches == "2" }
        });
        Site { routes: routes.collect(), is_local }
    }

    /// The best page for this address. Otherwise the methods that would do.
    fn find(&self, method: &str, parts: &[String]) -> Result<&Route<'a>, Vec<&'a str>> {
        let method = if method == "HEAD" { "GET" } else { method };
        let fitting: Vec<(Vec<u8>, &Route)> = self.routes.iter().filter_map(|route| route.fits(parts).map(|how| (how, route))).collect();
        let best = fitting.iter().filter(|(_, route)| route.method == method).min_by(|a, b| a.0.cmp(&b.0));
        best.map(|(_, route)| *route).ok_or_else(|| {
            let mut methods = Vec::new();
            for (_, route) in &fitting {
                for method in [route.method, if route.method == "GET" { "HEAD" } else { route.method }] {
                    if !methods.contains(&method) {
                        methods.push(method);
                    }
                }
            }
            methods
        })
    }
}

/// The parts of an address between its "/"s.
fn pieces(path: &str) -> impl Iterator<Item = &str> {
    path.strip_prefix('/').filter(|rest| !rest.is_empty()).into_iter().flat_map(|rest| rest.split('/'))
}

impl Part {
    fn new(part: &str, input: &Kind) -> Part {
        let Some(name) = part.strip_prefix('{').and_then(|part| part.strip_suffix('}')) else { return Part::Exact(part.into()) };
        let rest = name.strip_suffix("...");
        let field = |i: &usize| unsafe { input.field(*i) };
        let at = (0..input.fields).find(|i| field(i).0 == rest.unwrap_or(name)).unwrap_or_default();
        if rest.is_some() { Part::Rest(at) } else { Part::One(at, field(&at).1.tag) }
    }
}

impl Route<'_> {
    /// How well each part of an address fits, lowest first. None if one does not.
    fn fits(&self, parts: &[String]) -> Option<Vec<u8>> {
        let has_rest = matches!(self.parts.last(), Some(Part::Rest(_)));
        if if has_rest { parts.len() < self.parts.len() } else { parts.len() != self.parts.len() } {
            return None;
        }
        // What a page is given can be used as the name of a file.
        let is_plain = |part: &String| !part.is_empty() && !part.contains(['/', '\\', '\0']) && part != "." && part != "..";
        let mut how = Vec::new();
        for (i, own) in self.parts.iter().enumerate() {
            how.push(match own {
                Part::Exact(name) => (*name == parts[i]).then_some(0)?,
                Part::One(_, 0) => whole(&parts[i]).map(|_| 1)?,
                Part::One(_, 1) => number(&parts[i]).map(|_| 2)?,
                Part::One(..) => is_plain(&parts[i]).then_some(3)?,
                Part::Rest(_) => parts[i..].iter().all(is_plain).then_some(4)?,
            });
        }
        Some(how)
    }

    /// What the address says about one of the inputs, as JSON.
    fn from_address(&self, parts: &[String], input: usize) -> Option<String> {
        let mut out = String::new();
        for (i, own) in self.parts.iter().enumerate() {
            match own {
                Part::One(at, 0) if *at == input => out = whole(&parts[i])?.to_string(),
                Part::One(at, 1) if *at == input => out = format!("{:?}", number(&parts[i])?),
                Part::One(at, _) if *at == input => write_text(&parts[i], &mut out),
                Part::Rest(at) if *at == input => write_text(&parts[i..].join("/"), &mut out),
                _ => continue,
            }
            return Some(out);
        }
        None
    }
}

fn whole(text: &str) -> Option<i64> {
    let digits = text.strip_prefix('-').unwrap_or(text);
    digits.bytes().all(|b| b.is_ascii_digit()).then(|| text.parse().ok()).flatten()
}

fn number(text: &str) -> Option<f64> {
    let is_plain = text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'-' | b'+' | b'.' | b'e' | b'E'));
    text.parse().ok().filter(|value: &f64| is_plain && value.is_finite())
}

// ---- what a visitor sent

struct Request {
    method: String,
    path: String,
    query: String,
    headers: Headers,
    /// HTTP/1.0
    is_old: bool,
    /// Whether the next request can come on the same connection.
    can_stay: bool,
}

/// Why there will be no page.
enum Trouble {
    /// Nobody is there any more.
    Gone,
    Refused(Reply),
}

impl From<io::Error> for Trouble {
    fn from(e: io::Error) -> Trouble {
        match e.kind() {
            io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => refuse(408, "this request took too long to arrive"),
            _ => Trouble::Gone,
        }
    }
}

fn refuse(status: u16, why: impl Into<String>) -> Trouble {
    // Some of what a visitor sent may be in it, but not all of a big one.
    let mut why = why.into();
    if let Some((at, _)) = why.char_indices().nth(300) {
        why.truncate(at);
        why += "...";
    }
    Trouble::Refused(Reply::text(status, why))
}

/// How much follows the start of a request.
enum Size {
    Known(usize),
    Chunked,
}

/// A connection on which reading ends at some moment.
struct Wire {
    stream: TcpStream,
    since: Instant,
    most: Duration,
}

impl Wire {
    fn wait(&mut self, most: Duration) {
        (self.since, self.most) = (Instant::now(), most);
    }
}

fn is_late(e: &io::Error) -> bool {
    matches!(e.kind(), io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock)
}

impl Read for Wire {
    fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
        loop {
            let most = if is_crowded() { self.most.min(PATIENCE) } else { self.most };
            let left = most.saturating_sub(self.since.elapsed());
            if left < Duration::from_millis(1) {
                return Err(io::ErrorKind::TimedOut.into());
            }
            self.stream.set_read_timeout(Some(left.min(TICK)))?;
            match self.stream.read(into) {
                Err(e) if is_late(&e) => {}
                done => return done,
            }
        }
    }
}

/// Sends an answer, unless that takes too long.
struct Sender<'a> {
    stream: &'a TcpStream,
    start: Instant,
    /// When something was last taken, and how much it is by now.
    moved: Instant,
    sent: u64,
}

impl Write for Sender<'_> {
    fn write(&mut self, what: &[u8]) -> io::Result<usize> {
        loop {
            let time = self.start.elapsed();
            if is_crowded() && time > PATIENCE && self.sent / time.as_secs() < SLOWEST {
                return Err(io::ErrorKind::TimedOut.into());
            }
            match self.stream.write(what) {
                Err(e) if is_late(&e) && !cfg!(windows) && self.moved.elapsed() < SEND => {}
                Err(e) => return Err(e),
                Ok(count) => {
                    self.moved = Instant::now();
                    self.sent += count as u64;
                    return Ok(count);
                }
            }
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// The letters a name can have in HTTP.
fn is_name(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&byte)
}

fn all<'a>(headers: &'a Headers, name: &'a str) -> impl Iterator<Item = &'a str> {
    headers.iter().filter(move |(known, _)| known.eq_ignore_ascii_case(name)).map(|(_, value)| value.as_str())
}

/// One line, without its end. `left` is how much may still be read.
fn read_line(from: &mut impl BufRead, left: &mut usize) -> Result<Vec<u8>, Trouble> {
    let mut line = Vec::new();
    let got = from.take(*left as u64 + 1).read_until(b'\n', &mut line)?;
    if got > *left {
        return Err(refuse(431, "this request is too long"));
    }
    *left -= got;
    if line.last() != Some(&b'\n') {
        return Err(Trouble::Gone);
    }
    line.pop();
    if line.pop() != Some(b'\r') || line.iter().any(|b| *b < b' ' && *b != b'\t' || *b == 127) {
        return Err(refuse(400, "this is not a request"));
    }
    Ok(line)
}

impl Site<'_> {
    /// `only_head` becomes true if nothing may follow the start of the answer.
    fn read_head(&self, from: &mut impl BufRead, only_head: &mut bool) -> Result<(Request, Size), Trouble> {
        let bad = |why: &str| refuse(400, why);
        let mut left = BIGGEST_HEAD;
        let mut first = read_line(from, &mut left)?;
        if first.is_empty() {
            first = read_line(from, &mut left)?;
        }
        *only_head = first.starts_with(b"HEAD ");
        let first = String::from_utf8(first).ok().filter(|line| line.is_ascii()).ok_or_else(|| bad("this is not a request"))?;
        let mut words = first.split(' ');
        let (Some(method), Some(target), Some(version), None) = (words.next(), words.next(), words.next(), words.next()) else {
            return Err(bad("this is not a request"));
        };
        let version = version.strip_prefix("HTTP/").map(str::as_bytes);
        let is_old = match version {
            Some([b'1', b'.', b'0']) => true,
            Some([b'1', b'.', b'0'..=b'9']) => false,
            Some([b'0'..=b'9', b'.', b'0'..=b'9'] | [b'0'..=b'9']) => return Err(refuse(505, "this only speaks HTTP/1.1")),
            _ => return Err(bad("this is not a request")),
        };
        if method.is_empty() || !method.bytes().all(is_name) || target.is_empty() || target.contains(['#', '\t']) {
            return Err(bad("this is not a request"));
        }

        let mut headers = Headers::new();
        loop {
            let line = read_line(from, &mut left)?;
            if line.is_empty() {
                break;
            }
            if headers.len() == MOST_HEADERS {
                return Err(refuse(431, "this request has too many headers"));
            }
            let colon = line.iter().position(|b| *b == b':').filter(|at| *at > 0 && line[..*at].iter().all(|b| is_name(*b)));
            let colon = colon.ok_or_else(|| bad("this request has a broken header"))?;
            let part = |bytes: &[u8]| String::from_utf8_lossy(bytes).trim_matches([' ', '\t']).to_string();
            headers.push((part(&line[..colon]), part(&line[colon + 1..])));
        }

        let size = size_of_body(&headers, is_old)?;
        if !matches!(method, "GET" | "HEAD" | "POST" | "PUT" | "PATCH" | "DELETE" | "OPTIONS") {
            return Err(refuse(501, format!("{method} is not known here")));
        }
        // A whole address says itself which site is meant.
        let whole = ["http://", "https://"].iter().find_map(|start| target.get(..start.len()).filter(|t| t.eq_ignore_ascii_case(start)).map(|_| &target[start.len()..]));
        let (named, target) = match whole {
            Some(rest) => rest.split_at(rest.find(['/', '?']).unwrap_or(rest.len())),
            None => ("", target),
        };
        let mut hosts = all(&headers, "host");
        let host = match (hosts.next(), hosts.next()) {
            (Some(host), None) => Some(host),
            (None, _) if is_old => None,
            _ => return Err(bad("this request has to name one host")),
        };
        for host in [host, whole.map(|_| named)].into_iter().flatten() {
            if self.is_local && !is_this_computer(host) {
                return Err(refuse(421, "this site only answers as localhost"));
            }
        }
        let host = if whole.is_some() { Some(named) } else { host };
        if !matches!(method, "GET" | "HEAD" | "OPTIONS") && is_from_elsewhere(&headers, host) {
            return Err(refuse(403, "another site can't do this for you"));
        }
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        let path = if path.is_empty() { "/" } else { path };
        if !path.starts_with('/') && !(method == "OPTIONS" && path == "*") {
            return Err(bad("this is not a request"));
        }
        let closes = all(&headers, "connection").flat_map(|line| line.split(',')).any(|word| word.trim().eq_ignore_ascii_case("close"));
        let (method, path, query) = (method.into(), path.into(), query.into());
        drop(hosts);
        Ok((Request { method, path, query, headers, is_old, can_stay: !is_old && !closes }, size))
    }
}

fn size_of_body(headers: &Headers, is_old: bool) -> Result<Size, Trouble> {
    let mut lengths = all(headers, "content-length");
    let mut codings = all(headers, "transfer-encoding");
    let bad = || refuse(400, "it is not clear how long this request is");
    match (lengths.next(), codings.next()) {
        (None, None) => Ok(Size::Known(0)),
        (Some(length), None) => {
            if lengths.next().is_some() || length.is_empty() || !length.bytes().all(|b| b.is_ascii_digit()) {
                return Err(bad());
            }
            match length.parse::<usize>() {
                Ok(length) if length <= BIGGEST_BODY => Ok(Size::Known(length)),
                _ => Err(too_big()),
            }
        }
        (None, Some(_)) if is_old => Err(bad()),
        (None, Some(coding)) if coding.eq_ignore_ascii_case("chunked") && codings.next().is_none() => Ok(Size::Chunked),
        (None, Some(_)) => Err(refuse(501, "this request is packed in a way that is not known here")),
        _ => Err(bad()),
    }
}

fn too_big() -> Trouble {
    refuse(413, "this is too big; 10 MB is the most")
}

/// The name of this computer for itself, with or without a port.
fn is_this_computer(host: &str) -> bool {
    let name = match host.rsplit_once(':') {
        Some((name, port)) if port.bytes().all(|b| b.is_ascii_digit()) => name,
        _ => host,
    };
    let is_own = name.parse::<std::net::Ipv4Addr>().is_ok_and(|ip| ip.is_loopback());
    name.eq_ignore_ascii_case("localhost") || is_own || name == "[::1]"
}

/// Whether a page of another site makes the browser send this. It would come
/// with the visitor's cookies.
fn is_from_elsewhere(headers: &Headers, host: Option<&str>) -> bool {
    if let Some(from) = http::find(headers, "sec-fetch-site") {
        return !matches!(from, "same-origin" | "none");
    }
    let Some(origin) = http::find(headers, "origin") else { return false };
    let plain = |host: &str| {
        let host = host.to_ascii_lowercase();
        host.strip_suffix(":80").or_else(|| host.strip_suffix(":443")).map(str::to_string).unwrap_or(host)
    };
    let from = origin.split_once("://").map(|(_, from)| plain(from));
    from.is_none() || from != host.map(plain)
}

fn read_body(from: &mut impl BufRead, size: &Size) -> Result<Vec<u8>, Trouble> {
    let mut body = Vec::new();
    let mut exactly = |from: &mut dyn BufRead, count: usize| {
        let got = from.take(count as u64).read_to_end(&mut body)?;
        if got < count { Err(Trouble::Gone) } else { Ok(body.len()) }
    };
    if let Size::Known(length) = size {
        exactly(from, *length)?;
        return Ok(body);
    }
    let bad = || refuse(400, "a piece of this request is broken");
    let mut total = 0;
    loop {
        let line = read_line(from, &mut 4096)?;
        let digits = line.split(|b| matches!(b, b';' | b' ' | b'\t')).next().unwrap_or_default();
        if digits.is_empty() || digits.len() > 8 || !digits.iter().all(u8::is_ascii_hexdigit) {
            return Err(bad());
        }
        let count = usize::from_str_radix(&String::from_utf8_lossy(digits), 16).map_err(|_| bad())?;
        if count == 0 {
            let mut left = BIGGEST_HEAD;
            while !read_line(from, &mut left)?.is_empty() {}
            return Ok(body);
        }
        total += count;
        if total > BIGGEST_BODY {
            return Err(too_big());
        }
        exactly(from, count)?;
        let mut end = [0; 2];
        from.read_exact(&mut end)?;
        if end != *b"\r\n" {
            return Err(bad());
        }
    }
}

/// The parts of an address, with what is written like %20 made readable.
fn read_address(path: &str) -> Result<Vec<String>, Trouble> {
    let bad = || refuse(400, "the address is not proper text");
    pieces(path)
        .map(|part| {
            let mut rest = part.split('%').skip(1);
            if !rest.all(|after| after.len() >= 2 && after.bytes().take(2).all(|b| b.is_ascii_hexdigit())) {
                return Err(bad());
            }
            String::from_utf8(http::unescape(part)).map_err(|_| bad())
        })
        .collect()
}

// ---- the inputs of a page

/// What came along with a request.
enum Given<'a> {
    /// Names with texts, as in an address or a form.
    Form(Vec<(String, String)>),
    Json(Json<'a>),
    /// Something in another way, which only the page can make sense of.
    Unknown,
}

/// a=1&b=2, without the names that the page does not know.
fn read_form(text: &str, page: &Kind, what: &str) -> Result<Vec<(String, String)>, Trouble> {
    let plain = |part: &str| String::from_utf8(http::unescape(&part.replace('+', " "))).map_err(|_| refuse(400, format!("{what} is not proper text")));
    let mut found = Vec::new();
    for pair in text.split('&').filter(|pair| !pair.is_empty()) {
        let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
        let name = if name.contains(['%', '+']) { Cow::from(plain(name)?) } else { name.into() };
        if !(0..page.fields).any(|i| unsafe { page.field(i) }.0 == name) {
            continue;
        }
        if found.len() == MOST_FIELDS {
            return Err(refuse(413, format!("{what} has too many fields")));
        }
        found.push((name.into_owned(), plain(value)?));
    }
    Ok(found)
}

/// A form that files can be sent with.
fn read_parts(body: &[u8], kind: &str) -> Result<Vec<(String, String)>, Trouble> {
    let bad = || refuse(400, "this form is broken");
    let border = setting(kind, "boundary").filter(|b| !b.is_empty() && b.len() <= 70).ok_or_else(bad)?;
    let border = format!("\r\n--{border}");
    let find = |from: &[u8], what: &[u8]| from.windows(what.len()).position(|part| part == what);
    let mut found = Vec::new();
    // The first border has no line before it.
    let mut rest = body.strip_prefix(&border.as_bytes()[2..]).ok_or_else(bad)?;
    loop {
        if rest.starts_with(b"--") {
            return Ok(found);
        }
        rest = rest.strip_prefix(b"\r\n").ok_or_else(bad)?;
        let end = find(rest, border.as_bytes()).ok_or_else(bad)?;
        let part = &rest[..end];
        rest = &rest[end + border.len()..];
        let start = find(part, b"\r\n\r\n").ok_or_else(bad)?;
        let head = String::from_utf8_lossy(&part[..start]);
        let about = head.split("\r\n").filter_map(|line| line.split_once(':')).find(|(name, _)| name.eq_ignore_ascii_case("content-disposition"));
        let name = about.and_then(|(_, about)| setting(about, "name")).ok_or_else(bad)?;
        // Browsers write quotes and line ends in a name this way.
        let name = name.replace("%22", "\"").replace("%0D", "\r").replace("%0A", "\n");
        let value = String::from_utf8(part[start + 4..].to_vec()).map_err(|_| refuse(400, format!("{name} is not text")))?;
        found.push((name, value));
    }
}

/// The value of name="..." after the first ";".
fn setting(from: &str, wanted: &str) -> Option<String> {
    let mut rest = from.split_once(';')?.1;
    loop {
        let (name, after) = rest.split_once('=')?;
        let name = name.trim_matches([' ', ';', '\t']);
        let (value, next) = match after.strip_prefix('"') {
            Some(quoted) => quoted.split_once('"')?,
            None => after.split_once(';').unwrap_or((after, "")),
        };
        if name.eq_ignore_ascii_case(wanted) {
            return Some(value.trim().to_string());
        }
        rest = next;
    }
}

impl<'a> Given<'a> {
    fn read(body: &'a [u8], headers: &Headers, page: &Kind) -> Result<Given<'a>, Trouble> {
        if body.is_empty() {
            return Ok(Given::Form(Vec::new()));
        }
        let kind = http::find(headers, "content-type").unwrap_or_default();
        let plain = kind.split(';').next().unwrap_or_default().trim().to_ascii_lowercase();
        let is_form = matches!(plain.as_str(), "" | "application/x-www-form-urlencoded");
        // Many people send JSON without saying so.
        let starts = body.iter().find(|b| !b.is_ascii_whitespace()) == Some(&b'{');
        if plain == "application/json" || plain.ends_with("+json") || is_form && starts {
            let text = std::str::from_utf8(body).map_err(|_| refuse(400, "the JSON is not proper text"))?;
            let whole = Json::new(text).map_err(|why| refuse(400, why))?;
            return if whole.is_group() { Ok(Given::Json(whole)) } else { Err(refuse(400, "the JSON has to be a group, like {\"name\": \"...\"}")) };
        }
        match plain.as_str() {
            "multipart/form-data" => read_parts(body, kind).map(Given::Form),
            _ if is_form => read_form(&String::from_utf8_lossy(body), page, "the form").map(Given::Form),
            _ => Ok(Given::Unknown),
        }
    }

    /// An input as JSON, or None if it is not there.
    fn find(&self, name: &str, kind: &Kind) -> Result<Option<String>, Trouble> {
        let form = match self {
            Given::Json(whole) => return Ok(whole.get(name).map(|value| value.source().to_string())),
            Given::Form(form) => form,
            Given::Unknown => return Ok(None),
        };
        let mut values = form.iter().filter(|(known, _)| known == name).map(|(_, value)| value.as_str());
        if kind.tag == 4 {
            let item = unsafe { kind.item() };
            let found: Vec<String> = values.map(|value| from_text(name, value, item)).filter_map(Result::transpose).collect::<Result<_, _>>()?;
            return Ok((!found.is_empty()).then(|| format!("[{}]", found.join(", "))));
        }
        match (values.next(), values.next()) {
            (Some(_), Some(_)) => Err(refuse(400, format!("{name} is there twice"))),
            (Some(value), None) => from_text(name, value, kind),
            _ => Ok(None),
        }
    }
}

/// What someone wrote in a form, as JSON. Nothing at all is as good as left out.
fn from_text(name: &str, value: &str, kind: &Kind) -> Result<Option<String>, Trouble> {
    let word = value.trim();
    let shown = || {
        let start: String = word.chars().take(60).collect();
        format!("{:?}", if start.len() < word.len() { start + "..." } else { start })
    };
    let mut out = String::new();
    match kind.tag {
        3 => write_text(&value.replace("\r\n", "\n"), &mut out),
        2 => out = match word.to_ascii_lowercase().as_str() {
            "" | "true" | "on" | "yes" | "1" => "true".into(),
            "false" | "off" | "no" | "0" => "false".into(),
            _ => return Err(refuse(400, format!("{name} is {}, not true or false", shown()))),
        },
        _ if word.is_empty() => return Ok(None),
        0 => out = whole(word).ok_or_else(|| refuse(400, format!("{name} is {}, not a whole number", shown())))?.to_string(),
        1 => out = format!("{:?}", number(word).ok_or_else(|| refuse(400, format!("{name} is {}, not a number", shown())))?),
        _ => out = Json::new(word).map_err(|why| refuse(400, format!("{name}: {why}")))?.source().to_string(),
    }
    Ok(Some(out))
}

/// What was wrong with a value, for someone who does not know that it became
/// JSON on the way.
fn for_visitor(why: &str) -> String {
    if let Some((field, place)) = why.strip_prefix("the JSON has no ").and_then(|rest| rest.split_once(" in ")) {
        return format!("{place} has no {field}");
    }
    why.strip_prefix("in the JSON, ").unwrap_or(why).to_string()
}

impl Route<'_> {
    /// Everything the page needs, as one JSON group.
    fn inputs(&self, parts: &[String], request: &Request, body: &[u8]) -> Result<String, Trouble> {
        let kind = self.tool.input();
        let from_address: Vec<Option<String>> = (0..kind.fields).map(|i| self.from_address(parts, i)).collect();
        if from_address.iter().all(Option::is_some) {
            return Ok(self.group(from_address));
        }
        let query = Given::Form(read_form(&request.query, kind, "the address")?);
        let body = Given::read(body, &request.headers, kind)?;
        let mut found = Vec::new();
        for (i, known) in from_address.into_iter().enumerate() {
            let (name, of) = unsafe { kind.field(i) };
            let mut value = known;
            for given in [&body, &query] {
                if value.is_none() {
                    value = given.find(name, of)?;
                }
            }
            if value.is_none() && unsafe { kind.default(i) }.is_none() {
                value = match (&body, of.tag) {
                    // A form says nothing about a box that is not ticked.
                    (Given::Form(_), 2) => Some("false".into()),
                    (Given::Form(_), 4) => Some("[]".into()),
                    (Given::Unknown, _) => return Err(refuse(415, "send this as a form or as JSON")),
                    _ => return Err(refuse(400, format!("{name} is missing"))),
                };
            }
            found.push(value);
        }
        Ok(self.group(found))
    }

    fn group(&self, values: Vec<Option<String>>) -> String {
        let mut out = String::from("{");
        for (i, value) in values.into_iter().enumerate() {
            if let Some(value) = value {
                if out.len() > 1 {
                    out.push_str(", ");
                }
                write_text(unsafe { self.tool.input().field(i) }.0, &mut out);
                out.push_str(": ");
                out.push_str(&value);
            }
        }
        out + "}"
    }

    /// Run the page.
    fn open(&self, request: Request, body: Vec<u8>, inputs: &str) -> (Reply, More) {
        let before = pool::counts();
        let kind = self.tool.input();
        let group = match unsafe { json::read(inputs, kind) } {
            Ok(group) => group,
            Err(why) => {
                let Trouble::Refused(reply) = refuse(400, for_visitor(&why)) else { return (Reply::text(400, words(400)), More::default()) };
                return (reply, More::default());
            }
        };
        let Request { method, path, headers, .. } = request;
        let wants_page = method != "HEAD" || self.result == Form::Html;
        let is_browser = wants_page && http::find(&headers, "accept").is_some_and(|accept| accept.contains("text/html"));
        let turn = self.reads.then(|| GATE.add(self.changes));
        let visit = Visit { method, path, headers, body, more: Mutex::default(), said: Mutex::default(), turn };
        let made = {
            let _working = work_for(&visit);
            // The page only looks at the group, so it is still whole after a failure.
            let made = unsafe {
                guard::run(self.tool.run(), group as *const u64, Way::Page).map(|made| {
                    let said = text(made).to_string();
                    values::free_str(made);
                    said
                })
            };
            show();
            made
        };
        turn.inspect(|turn| GATE.remove(*turn));
        unsafe { values::free(group, kind) };
        let after = pool::counts();
        if pool::is_checked() && after.0 - before.0 != after.1 - before.1 {
            complain(&format!("memory: {} {}: {} made, {} freed", visit.method, visit.path, after.0 - before.0, after.1 - before.1));
        }
        let mut more = visit.more.into_inner().unwrap_or_else(PoisonError::into_inner);
        match made {
            Ok(made) => {
                let mut reply = Reply::text(more.status.unwrap_or(200), if self.result == Form::Html && is_browser { whole_page(made) } else { made });
                reply.kind = self.kind.into();
                if self.result == Form::Nothing && more.status.is_none() {
                    reply.status = 204;
                }
                (reply, more)
            }
            Err(failure) => match failure.end {
                End::Stop(mut reply) => {
                    match reply.body {
                        // The status of a file is what the page said it is.
                        Body::File(..) if reply.status == 200 => reply.status = more.status.unwrap_or(200),
                        // What kind of text the page gives back says nothing about this one.
                        _ => more.headers.retain(|(name, _)| !name.eq_ignore_ascii_case("content-type")),
                    }
                    (*reply, more)
                }
                // The reason is for whoever runs the site.
                _ => (Reply::text(500, "Something went wrong here."), More::default()),
            },
        }
    }
}

/// What a browser needs before it shows a page well.
fn whole_page(page: String) -> String {
    let start: String = page.trim_start().chars().take(9).collect::<String>().to_ascii_lowercase();
    if start.starts_with("<!doctype") || start.starts_with("<html") {
        return page;
    }
    const START: &str = "<!doctype html>\n<meta charset=\"utf-8\">\n<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n";
    START.to_string() + &page
}

// ---- talking to a visitor

struct Outcome {
    reply: Reply,
    more: More,
    /// Whether what is said is left out, as for HEAD.
    only_head: bool,
    can_stay: bool,
}

impl Site<'_> {
    /// Read one request and work out what to say.
    fn answer(&self, wire: &mut BufReader<Wire>, only_head: &mut bool) -> Result<Outcome, Trouble> {
        wire.get_mut().wait(HEAD);
        let (request, size) = self.read_head(wire, only_head)?;
        let has_body = !matches!(size, Size::Known(0));
        let only_head = *only_head;
        let can_stay = request.can_stay && open_connections() < MOST_CONNECTIONS / 2;
        // What was not read is in the way of the next request.
        let early = |reply: Reply| Ok(Outcome { reply, more: More::default(), only_head, can_stay: can_stay && !has_body });
        let parts = if request.path == "*" { Vec::new() } else { read_address(&request.path)? };
        let allow = |mut methods: Vec<&str>| {
            methods.push("OPTIONS");
            methods.join(", ")
        };
        let found = if request.path == "*" { Err(vec!["GET", "HEAD", "POST", "PUT", "PATCH", "DELETE"]) } else { self.find(&request.method, &parts) };
        let route = match found {
            Ok(route) => route,
            Err(methods) if !methods.is_empty() => {
                let status = if request.method == "OPTIONS" { 204 } else { 405 };
                return early(Reply::text(status, words(status)).with("Allow", allow(methods)));
            }
            Err(_) => {
                // The same address without a "/" at the end.
                let shorter = parts.split_last().filter(|(last, rest)| last.is_empty() && !rest.is_empty() && !rest[0].is_empty());
                if shorter.is_some_and(|(_, rest)| self.find(&request.method, rest).is_ok()) {
                    let query = if request.query.is_empty() { String::new() } else { format!("?{}", request.query) };
                    return early(Reply::text(308, "").with("Location", format!("{}{query}", request.path.trim_end_matches('/'))));
                }
                return early(Reply::text(404, words(404)));
            }
        };
        if has_body && !request.is_old && http::find(&request.headers, "expect").is_some_and(|e| e.eq_ignore_ascii_case("100-continue")) {
            wire.get_mut().stream.write_all(b"HTTP/1.1 100 Continue\r\n\r\n")?;
        }
        wire.get_mut().wait(BODY);
        let body = read_body(wire, &size)?;
        let (reply, more) = match route.inputs(&parts, &request, &body) {
            Ok(inputs) => route.open(request, body, &inputs),
            Err(Trouble::Refused(reply)) => (reply, More::default()),
            Err(gone) => return Err(gone),
        };
        Ok(Outcome { reply, more, only_head, can_stay })
    }

    /// Answer someone until they hang up.
    fn talk(&self, stream: TcpStream) {
        let _ = stream.set_nodelay(true);
        let _ = stream.set_write_timeout(Some(SEND.min(TICK)));
        let mut wire = BufReader::new(Wire { stream, since: Instant::now(), most: IDLE });
        loop {
            // Others may be waiting for this place.
            wire.get_mut().wait(if open_connections() > MOST_CONNECTIONS / 2 { IDLE / 4 } else { IDLE });
            if wire.fill_buf().is_ok_and(<[u8]>::is_empty) || wire.buffer().is_empty() {
                return;
            }
            let mut only_head = false;
            let outcome = match self.answer(&mut wire, &mut only_head) {
                Ok(outcome) => outcome,
                Err(Trouble::Gone) => return,
                Err(Trouble::Refused(reply)) => Outcome { reply, more: More::default(), only_head, can_stay: false },
            };
            let can_stay = outcome.can_stay;
            if send(&wire.get_ref().stream, outcome).is_err() {
                return;
            }
            if !can_stay {
                return hang_up(wire);
            }
        }
    }
}

/// End a connection so that the answer still arrives. Closing it while more is
/// coming in would make the other side throw it away.
fn hang_up(mut wire: BufReader<Wire>) {
    if wire.get_ref().stream.shutdown(Shutdown::Write).is_err() {
        return;
    }
    wire.get_mut().wait(Duration::from_secs(3));
    let mut room = [0; 16 * 1024];
    while wire.get_mut().read(&mut room).is_ok_and(|got| got > 0) {}
}

fn send(stream: &TcpStream, outcome: Outcome) -> io::Result<()> {
    let now = Instant::now();
    let mut to = Sender { stream, start: now, moved: now, sent: 0 };
    let Outcome { reply, more, only_head, can_stay } = outcome;
    let mut head = format!("HTTP/1.1 {} {}\r\n", reply.status, words(reply.status));
    let mut add = |name: &str, value: &str| {
        let _ = write!(head, "{name}: {value}\r\n");
    };
    // What the page says itself counts more than what it is by default.
    let length = match &reply.body {
        Body::Bytes(bytes) => bytes.len() as u64,
        Body::File(_, _, count) => *count,
    };
    let is_empty = matches!(reply.status, 204 | 304);
    let own = |name: &str| more.headers.iter().any(|(known, _)| known.eq_ignore_ascii_case(name));
    add("Date", &outside::web_date(SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs() as i64)));
    if !is_empty && length > 0 && !own("content-type") {
        add("Content-Type", &reply.kind);
    }
    if !own("x-content-type-options") {
        add("X-Content-Type-Options", "nosniff");
    }
    for (name, value) in reply.headers.iter().filter(|(name, _)| !own(name)).chain(&more.headers) {
        add(name, value);
    }
    more.cookies.iter().for_each(|(_, cookie)| add("Set-Cookie", cookie));
    if !is_empty {
        add("Content-Length", &length.to_string());
    }
    if !can_stay {
        add("Connection", "close");
    }
    head.push_str("\r\n");
    let mut message = head.into_bytes();
    match reply.body {
        _ if only_head || is_empty => to.write_all(&message),
        Body::Bytes(bytes) => {
            message.extend_from_slice(&bytes);
            to.write_all(&message)
        }
        Body::File(mut file, start, count) => {
            to.write_all(&message)?;
            file.seek(SeekFrom::Start(start))?;
            let sent = io::copy(&mut BufReader::with_capacity(64 * 1024, file.take(count)), &mut to)?;
            if sent < count { Err(io::ErrorKind::UnexpectedEof.into()) } else { Ok(()) }
        }
    }
}

// ---- waiting for visitors

static CONNECTIONS: Mutex<usize> = Mutex::new(0);
static ONE_LEFT: Condvar = Condvar::new();
static OPEN: AtomicUsize = AtomicUsize::new(0);

fn open_connections() -> usize {
    OPEN.load(Ordering::Relaxed)
}

/// How many doors have someone in front of them for whom there is no place.
static WAITING: AtomicUsize = AtomicUsize::new(0);

fn is_crowded() -> bool {
    WAITING.load(Ordering::Relaxed) > 0
}

/// Where this program serves, or 0.
static PORT: AtomicU16 = AtomicU16::new(0);
/// How many pages of this site its own pages wait for.
static OWN: AtomicUsize = AtomicUsize::new(0);

/// A page waits for another page of the same site until this is dropped.
pub struct Inwards(());

/// To be called when something was connected to. If that is this same site,
/// the other page gets a place of its own and can use the same files, or both
/// would wait for each other.
pub fn is_inwards(to: &TcpStream) -> Result<Option<Inwards>, String> {
    let port = PORT.load(Ordering::Relaxed);
    let ends = (to.local_addr(), to.peer_addr());
    let is_own = matches!(ends, (Ok(from), Ok(to)) if port != 0 && to.port() == port && from.ip() == to.ip());
    let Some(visit) = current().filter(|_| is_own) else { return Ok(None) };
    if OWN.fetch_add(1, Ordering::Relaxed) >= MOST_CONNECTIONS {
        OWN.fetch_sub(1, Ordering::Relaxed);
        return Err("this site already waits for too many of its own pages".into());
    }
    visit.turn.inspect(|turn| GATE.let_go(*turn));
    drop(lock(&CONNECTIONS));
    ONE_LEFT.notify_all();
    Ok(Some(Inwards(())))
}

impl Drop for Inwards {
    fn drop(&mut self) {
        OWN.fetch_sub(1, Ordering::Relaxed);
    }
}

/// Serve on this port, for this computer only.
#[unsafe(no_mangle)]
pub extern "C" fn rt_web_port(pages: &Agent, port: i64, line: i64) -> ! {
    let Ok(port) = u16::try_from(port) else { fail(line, format!("{port} is not a port; use a number from 1 to 65535")) };
    let doors = or_fail(local(port), line);
    let port = doors[0].local_addr().map_or(port, |at| at.port());
    serve(&Site::new(pages, true), doors, &format!("http://localhost:{port}"))
}

/// Serve on an address like "0.0.0.0:8080", which others can reach too.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_web_at(pages: &Agent, place: *const Str, line: i64) -> ! {
    let place = unsafe { text(place) };
    if let Some(port) = place.strip_prefix("localhost:").and_then(|port| port.parse::<u16>().ok()) {
        rt_web_port(pages, port.into(), line);
    }
    let Ok(at) = place.parse::<SocketAddr>() else {
        if place.bytes().all(|b| b.is_ascii_digit()) && !place.is_empty() {
            fail(line, format!("write the port without quotes, like serve on {place}"));
        }
        fail(line, format!("{place:?} is not an address to serve on; write it like \"0.0.0.0:8080\""))
    };
    let door = or_fail(TcpListener::bind(at).map_err(|e| not_free(&e, at.port())), line);
    let at = door.local_addr().unwrap_or(at);
    let shown = if at.ip().is_unspecified() { format!("http://localhost:{} (open to other computers too)", at.port()) } else { format!("http://{at}") };
    serve(&Site::new(pages, at.ip().is_loopback()), vec![door], &shown)
}

/// Browsers go to either of the two addresses that "localhost" has.
fn local(port: u16) -> Result<Vec<TcpListener>, String> {
    let mut tries = 0;
    loop {
        let old = TcpListener::bind(("127.0.0.1", port)).map_err(|e| not_free(&e, port))?;
        let own = old.local_addr().map_or(port, |at| at.port());
        match TcpListener::bind(("::1", own)) {
            Ok(new) => return Ok(vec![old, new]),
            Err(e) if e.kind() == io::ErrorKind::AddrInUse && (port != 0 || tries < 20) => {
                if port != 0 {
                    return Err(not_free(&e, port));
                }
                tries += 1;
            }
            // Not every computer has the newer one.
            Err(_) => return Ok(vec![old]),
        }
    }
}

fn not_free(e: &io::Error, port: u16) -> String {
    let why = match e.kind() {
        io::ErrorKind::AddrInUse => "another program is using it".into(),
        io::ErrorKind::PermissionDenied if port < 1024 => "this system keeps those under 1024 for itself; use one like 8080".into(),
        io::ErrorKind::AddrNotAvailable => "this computer does not have that address".into(),
        _ => outside::why(e),
    };
    format!("can't serve on port {port}: {why}")
}

fn serve(site: &Site, doors: Vec<TcpListener>, shown: &str) -> ! {
    crate::flush();
    let mut out = io::stdout();
    let _ = writeln!(out, "{shown}").and_then(|()| out.flush());
    start::ignore_hang_ups();
    start::allow_many_files();
    PORT.store(doors[0].local_addr().map_or(0, |at| at.port()), Ordering::Relaxed);
    std::thread::scope(|scope| {
        for door in &doors {
            scope.spawn(move || loop {
                let Ok((stream, _)) = door.accept() else {
                    // Usually too many open files. Some will be closed soon.
                    std::thread::sleep(Duration::from_millis(50));
                    continue;
                };
                let mut count = lock(&CONNECTIONS);
                let is_full = |count: usize| count >= MOST_CONNECTIONS + OWN.load(Ordering::Relaxed);
                if is_full(*count) {
                    WAITING.fetch_add(1, Ordering::Relaxed);
                    while is_full(*count) {
                        count = ONE_LEFT.wait(count).unwrap_or_else(PoisonError::into_inner);
                    }
                    WAITING.fetch_sub(1, Ordering::Relaxed);
                }
                *count += 1;
                OPEN.store(*count, Ordering::Relaxed);
                drop(count);
                let work = move || {
                    pool::enter();
                    {
                        let _stack = start::Spare::new();
                        site.talk(stream);
                    }
                    pool::leave();
                    one_left();
                };
                if std::thread::Builder::new().stack_size(STACK).spawn_scoped(scope, work).is_err() {
                    one_left();
                }
            });
        }
    });
    std::process::exit(1)
}

fn one_left() {
    let mut count = lock(&CONNECTIONS);
    *count -= 1;
    OPEN.store(*count, Ordering::Relaxed);
    ONE_LEFT.notify_one();
}
