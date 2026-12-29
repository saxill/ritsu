//! Small web servers that run inside a test, and running a program against them.
#![allow(dead_code)]

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::{fs, thread};

pub struct Request {
    pub line: String,
    pub headers: Vec<String>,
    pub body: String,
}

impl Request {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find_map(|h| {
            let (n, v) = h.split_once(':')?;
            n.eq_ignore_ascii_case(name).then(|| v.trim())
        })
    }
}

pub fn read(stream: &mut impl Read) -> Option<Request> {
    let mut reader = BufReader::new(stream);
    let mut lines = Vec::new();
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).ok()? == 0 {
            return None;
        }
        let line = line.trim_end().to_string();
        if line.is_empty() {
            break;
        }
        lines.push(line);
    }
    let mut request = Request { line: lines.remove(0), headers: lines, body: String::new() };
    let length = request.header("content-length").map_or(0, |l| l.parse().unwrap());
    let mut body = vec![0; length];
    reader.read_exact(&mut body).ok()?;
    request.body = String::from_utf8(body).unwrap();
    Some(request)
}

pub fn answer(status: &str, headers: &str, body: &str) -> String {
    format!("HTTP/1.1 {status}\r\n{headers}Content-Length: {}\r\n\r\n{body}", body.len())
}

/// Answer every request with `respond`. Gives back the port.
pub fn serve(respond: impl Fn(Request) -> String + Send + 'static) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            if let Some(request) = read(&mut stream) {
                let _ = stream.write_all(respond(request).as_bytes());
            }
        }
    });
    port
}

pub struct Ran {
    pub status: Option<i32>,
    pub out: String,
    pub err: String,
}

/// Settings of this computer that would change what a program does.
const SETTINGS: [&str; 11] = [
    "http_proxy", "https_proxy", "HTTP_PROXY", "HTTPS_PROXY", "all_proxy", "ALL_PROXY", "no_proxy", "NO_PROXY", "SSL_CERT_FILE",
    "ANTHROPIC_API_KEY", "ANTHROPIC_BASE_URL",
];

/// Build a program. Gives back a command that runs it and counts its memory.
pub fn program(code: &str) -> Command {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let name = format!("{}{}", env!("CARGO_CRATE_NAME"), NEXT.fetch_add(1, Ordering::Relaxed));
    let base: PathBuf = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let (source, exe) = (base.with_extension("rit"), base.with_extension("exe"));
    fs::write(&source, code).unwrap();
    let built = Command::new(env!("CARGO_BIN_EXE_ritsu")).arg("build").arg(&source).arg("-o").arg(&exe).output().unwrap();
    assert!(built.status.success(), "{}", String::from_utf8_lossy(&built.stderr));
    let mut command = Command::new(&exe);
    for name in SETTINGS {
        command.env_remove(name);
    }
    command.env("RITSU_MEMORY", "1");
    command
}

/// Everything that was made has to be freed by the end.
pub fn assert_nothing_leaked(err: &str) {
    let last = err.lines().last().unwrap_or("");
    let counts: Vec<&str> = last.split(' ').collect();
    assert!(counts.len() == 5 && counts[0] == "memory:" && counts[1] == counts[3], "leaked: {err}");
}

pub fn run(code: &str, variables: &[(&str, &str)]) -> Ran {
    let done = program(code).envs(variables.iter().copied()).output().unwrap();
    let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    let ran = Ran { status: done.status.code(), out: text(&done.stdout), err: text(&done.stderr) };
    if ran.status == Some(0) {
        assert_nothing_leaked(&ran.err);
    }
    ran
}
