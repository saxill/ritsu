//! Web requests. One request per connection, over HTTP/1.1, encrypted for
//! https addresses with rustls. Certificates are checked against Mozilla's
//! list, which is part of the program, and SSL_CERT_FILE if it is set.

use std::fmt::Write as _;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use rustls::pki_types::{CertificateDer, ServerName, pem::PemObject};
use rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned};

use crate::{fail, or_fail, web};
use crate::values::{List, Str, items, new_text, rt_record_new, text};

const CONNECT: Duration = Duration::from_secs(10);
const WAIT: Duration = Duration::from_secs(300);
const MOST_MOVES: usize = 10;
const BIGGEST: u64 = 1 << 30;

pub type Headers = Vec<(String, String)>;

pub struct Answer {
    pub status: u16,
    pub reason: String,
    pub body: String,
    /// There was more than was asked for, and the rest was not read.
    pub cut: bool,
}

/// Mistakes in the program itself, as opposed to trouble on the way.
enum Trouble {
    Mistake(String),
    OnTheWay(String),
}

use Trouble::{Mistake, OnTheWay};

type Result<T> = std::result::Result<T, Trouble>;

// ---- called by programs

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_http_get(url: *const Str, headers: *const List, line: i64) -> *mut Str {
    let url = unsafe { text(url) };
    page(url, unsafe { ask("GET", url, headers, None, false) }, line)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_http_post(url: *const Str, body: *const Str, headers: *const List, json: u8, line: i64) -> *mut Str {
    let (url, body) = unsafe { (text(url), text(body)) };
    page(url, unsafe { ask("POST", url, headers, Some(body), json != 0) }, line)
}

/// Gives back (status, body, where it points), without going there.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_http_once(url: *const Str, headers: *const List, most: i64, line: i64) -> *mut u64 {
    let url = unsafe { text(url) };
    let answer = unsafe { headers_from(headers) }.and_then(|given| {
        let address = Address::read(url).map_err(Mistake)?;
        let most = u64::try_from(most).map_err(|_| Mistake(format!("can't read {most} bytes")))?;
        let (answer, answered) = send("GET", &address, &given, None, WAIT, most)?;
        let location = match (answer.status, find(&answered, "location")) {
            (301 | 302 | 303 | 307 | 308, Some(to)) => {
                let next = address.moved_to(to).map_err(|_| OnTheWay(format!("{} sent this request to a place that makes no sense", address.host)))?;
                format!("{}://{}{}", if next.secure { "https" } else { "http" }, next.for_host_header(), next.path)
            }
            _ => String::new(),
        };
        Ok((answer.status, answer.body, location, answer.cut))
    });
    let (status, body, location, cut) = or_fail(answer.map_err(|(Mistake(why) | OnTheWay(why))| why), line);
    let record = rt_record_new(4);
    unsafe {
        record.write(u64::from(status));
        record.add(1).write(new_text(&body) as u64);
        record.add(2).write(new_text(&location) as u64);
        record.add(3).write(u64::from(cut));
    }
    record
}

/// Gives back (status, body). Trouble on the way is status 0, with the reason.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_http_request(
    method: *const Str,
    url: *const Str,
    headers: *const List,
    body: *const Str,
    json: u8,
    line: i64,
) -> *mut u64 {
    let (method, url, body) = unsafe { (text(method), text(url), text(body)) };
    if method.is_empty() || !method.bytes().all(|b| b.is_ascii_uppercase()) {
        fail(line, format!("{method:?} is not a request method; use one like \"GET\" or \"DELETE\""));
    }
    let body = (!body.is_empty() || matches!(method, "POST" | "PUT" | "PATCH")).then_some(body);
    let answer = match unsafe { ask(method, url, headers, body, json != 0) } {
        Ok(answer) => Ok((answer.status, answer.body)),
        Err(OnTheWay(why)) => Ok((0, why)),
        Err(Mistake(what)) => Err(what),
    };
    let (status, body) = or_fail(answer, line);
    let record = rt_record_new(2);
    unsafe {
        record.write(u64::from(status));
        record.add(1).write(new_text(&body) as u64);
    }
    record
}

fn page(url: &str, answer: Result<Answer>, line: i64) -> *mut Str {
    new_text(&or_fail(read_page(url, answer), line))
}

fn read_page(url: &str, answer: Result<Answer>) -> std::result::Result<String, String> {
    match answer {
        Ok(answer) if answer.status < 400 => Ok(answer.body),
        Ok(answer) => {
            // What follows "?" can hold a secret, so it is not shown.
            let shown = url.split(['?', '#']).next().unwrap_or(url);
            let mut msg = format!("{shown} answered {} {}", answer.status, answer.reason).trim_end().to_string();
            let said: String = answer.body.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(300).collect();
            if !said.is_empty() && !said.starts_with('<') {
                let _ = write!(msg, ": {said}");
            }
            Err(msg)
        }
        Err(OnTheWay(why) | Mistake(why)) => Err(why),
    }
}

unsafe fn headers_from(headers: *const List) -> Result<Headers> {
    let mut given = Headers::new();
    for header in unsafe { items(headers) } {
        let header = unsafe { text(*header as *const Str) };
        if header.contains(['\r', '\n', '\0']) {
            return Err(Mistake("a header can't have a line break in it".into()));
        }
        let name_is_fine = |n: &str| !n.is_empty() && n.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.!#$%&'*+^`|~".contains(&b));
        match header.split_once(':') {
            Some((name, value)) if name_is_fine(name) => given.push((name.into(), value.trim().into())),
            _ => return Err(Mistake(format!("{header:?} is not a header; write it like \"Name: value\""))),
        }
    }
    Ok(given)
}

unsafe fn ask(method: &str, url: &str, headers: *const List, body: Option<&str>, json: bool) -> Result<Answer> {
    let mut given = unsafe { headers_from(headers) }?;
    if body.is_some() && !has(&given, "content-type") {
        let kind = if json { "application/json" } else { "text/plain; charset=utf-8" };
        given.push(("Content-Type".into(), kind.into()));
    }
    follow(method, Address::read(url).map_err(Mistake)?, given, body)
}

/// Send something to exactly this address, also if it says to go elsewhere.
/// Gives back the answer and its headers, or what went wrong on the way.
pub fn post(url: &str, headers: &Headers, body: &str, wait: Duration) -> std::result::Result<(Answer, Headers), String> {
    let sent = Address::read(url).map_err(Mistake).and_then(|address| send("POST", &address, headers, Some(body), wait, 0));
    sent.map_err(|(Mistake(why) | OnTheWay(why))| why)
}

fn has(headers: &Headers, name: &str) -> bool {
    find(headers, name).is_some()
}

pub fn find<'a>(headers: &'a Headers, name: &str) -> Option<&'a str> {
    headers.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
}

// ---- addresses

#[derive(Clone, PartialEq)]
struct Address {
    secure: bool,
    host: String,
    port: u16,
    /// Everything after the host, ready to be sent.
    path: String,
}

impl Address {
    fn read(url: &str) -> std::result::Result<Address, String> {
        let wrong = |why: &str| Err(format!("{url:?} is not a web address; {why}"));
        let url = url.trim();
        let lower = url.get(..8).unwrap_or(url).to_ascii_lowercase();
        let (secure, rest) = if lower.starts_with("https://") {
            (true, &url[8..])
        } else if lower.starts_with("http://") {
            (false, &url[7..])
        } else {
            return wrong("it has to start with http:// or https://");
        };
        let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        let (place, path) = rest.split_at(end);
        if place.contains('@') {
            return wrong("send a name and password in a header instead");
        }
        // [::1]:80 has colons inside the brackets.
        let port_at = place.rfind(':').filter(|at| !place[*at..].contains(']'));
        let (host, port) = match port_at {
            Some(at) => match place[at + 1..].parse() {
                Ok(port) => (&place[..at], port),
                Err(_) => return wrong("the part after \":\" has to be a number"),
            },
            None => (place, if secure { 443 } else { 80 }),
        };
        let host = host.to_ascii_lowercase();
        // Brackets go around an address made of numbers, and nowhere else. Any
        // others would fill a question and push the name out of it.
        let allowed = match host.strip_prefix('[').and_then(|inside| inside.strip_suffix(']')) {
            Some(inside) => inside.bytes().all(|b| b.is_ascii_hexdigit() || b":.".contains(&b)),
            None => host.bytes().all(|b| b.is_ascii_alphanumeric() || b"-._:".contains(&b)),
        };
        if host.is_empty() || !allowed {
            return wrong("the name of the site is missing or has a letter that is not allowed");
        }
        Ok(Address { secure, host, port, path: Address::tidy(path) })
    }

    /// Leave out the part after "#", and write unusual letters the way the web wants.
    fn tidy(path: &str) -> String {
        let path = path.split('#').next().unwrap_or("");
        let mut out = String::from(if path.starts_with('/') { "" } else { "/" });
        for byte in path.bytes() {
            if byte.is_ascii_graphic() && !b"\"<>\\^`{|}".contains(&byte) {
                out.push(byte as char);
            } else {
                let _ = write!(out, "%{byte:02X}");
            }
        }
        out
    }

    /// Where a "Location" header points, seen from here.
    fn moved_to(&self, to: &str) -> std::result::Result<Address, String> {
        let scheme = if self.secure { "https:" } else { "http:" };
        // "://" further on, as in "/login?next=http://…", is not a scheme.
        let has_scheme = |(s, _): (&str, &str)| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"+-.".contains(&b));
        if to.split_once("://").is_some_and(has_scheme) {
            return Address::read(to);
        }
        if to.starts_with("//") {
            return Address::read(&format!("{scheme}{to}"));
        }
        let path = if to.starts_with('/') {
            Address::tidy(to)
        } else {
            let here = self.path.split('?').next().unwrap_or("/");
            if to.starts_with('?') {
                Address::tidy(&format!("{here}{to}"))
            } else {
                Address::tidy(&format!("{}/{to}", here.rsplit_once('/').map_or("", |(folder, _)| folder)))
            }
        };
        Ok(Address { path, ..self.clone() })
    }

    fn name_and_port(&self) -> String {
        format!("{}:{}", self.host, self.port)
    }

    fn for_host_header(&self) -> String {
        if self.port == if self.secure { 443 } else { 80 } { self.host.clone() } else { self.name_and_port() }
    }
}

// ---- requests

fn follow(method: &str, mut address: Address, mut headers: Headers, mut body: Option<&str>) -> Result<Answer> {
    let mut method = method;
    let first = address.host.clone();
    for _ in 0..=MOST_MOVES {
        let (answer, answered) = send(method, &address, &headers, body, WAIT, 0)?;
        let to = match (answer.status, find(&answered, "location")) {
            (301 | 302 | 303 | 307 | 308, Some(to)) => to,
            _ => return Ok(answer),
        };
        let next = address.moved_to(to).map_err(|_| OnTheWay(format!("{} sent this request to a place that makes no sense", address.host)))?;
        if address.secure && !next.secure {
            return Err(OnTheWay(format!("{} sent this request to an address that is not https, which is not safe", address.host)));
        }
        if matches!(answer.status, 301..=303) && !matches!(method, "GET" | "HEAD") {
            method = "GET";
            body = None;
            headers.retain(|(name, _)| !name.eq_ignore_ascii_case("content-type"));
        }
        if (&next.host, next.port, next.secure) != (&address.host, address.port, address.secure) {
            // Keys and passwords are for the first site only, whatever the header is called.
            const HARMLESS: [&str; 4] = ["accept", "accept-language", "content-type", "user-agent"];
            headers.retain(|(name, _)| HARMLESS.iter().any(|h| name.eq_ignore_ascii_case(h)));
        }
        address = next;
    }
    Err(OnTheWay(format!("{first} keeps sending this request somewhere else")))
}

/// Of the answer, at most `most` bytes are read, or all of it if 0.
fn send(method: &str, address: &Address, headers: &Headers, body: Option<&str>, wait: Duration, most: u64) -> Result<(Answer, Headers)> {
    let proxy = proxy_for(address)?;
    let target = match &proxy {
        // A proxy needs to know the whole address; with https it only passes bytes on.
        Some(_) if !address.secure => format!("http://{}{}", address.for_host_header(), address.path),
        _ => address.path.clone(),
    };
    let mut message = format!("{method} {target} HTTP/1.1\r\n");
    let mut add = |name: &str, value: &str| {
        let _ = write!(message, "{name}: {value}\r\n");
    };
    if !has(headers, "host") {
        add("Host", &address.for_host_header());
    }
    for (name, value) in [("User-Agent", "ritsu"), ("Accept", "*/*")] {
        if !has(headers, name) {
            add(name, value);
        }
    }
    add("Connection", "close");
    if let (Some(Proxy { login: Some(login), .. }), false) = (&proxy, address.secure) {
        add("Proxy-Authorization", login);
    }
    for (name, value) in headers {
        // These describe how the message is sent, which is decided here.
        if !["connection", "content-length", "transfer-encoding"].iter().any(|n| name.eq_ignore_ascii_case(n)) {
            add(name, value);
        }
    }
    if let Some(body) = body {
        add("Content-Length", &body.len().to_string());
    }
    message.push_str("\r\n");
    message.push_str(body.unwrap_or(""));

    let trouble = |e: io::Error| OnTheWay(format!("could not reach {}: {}", address.host, reason(&e)));
    let _resting = web::rest();
    let stream = connect(address, proxy.as_ref(), wait)?;
    let _inwards = match &stream {
        Stream::Plain(stream) => web::is_inwards(stream).map_err(OnTheWay)?,
        Stream::Secure(_) => None,
    };
    let mut reader = BufReader::new(stream);
    // A site may answer, and hang up, before it has read everything.
    let sent = reader.get_mut().write_all(message.as_bytes()).and_then(|()| reader.get_mut().flush());
    match receive(&mut reader, method, most) {
        Ok(answer) => Ok(answer),
        Err(e) => Err(trouble(sent.err().unwrap_or(e))),
    }
}

/// What went wrong, in words that need no knowledge of sockets.
fn reason(e: &io::Error) -> String {
    match e.kind() {
        io::ErrorKind::ConnectionRefused => "nothing is answering there".into(),
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => "it took too long to answer".into(),
        io::ErrorKind::ConnectionReset | io::ErrorKind::UnexpectedEof | io::ErrorKind::BrokenPipe | io::ErrorKind::ConnectionAborted => {
            "it hung up before it finished answering".into()
        }
        _ => e.to_string(),
    }
}

// ---- connections

enum Stream {
    Plain(TcpStream),
    Secure(Box<StreamOwned<ClientConnection, TcpStream>>),
}

impl Read for Stream {
    fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
        match self {
            Stream::Plain(s) => s.read(into),
            Stream::Secure(s) => s.read(into),
        }
    }
}

impl Write for Stream {
    fn write(&mut self, from: &[u8]) -> io::Result<usize> {
        match self {
            Stream::Plain(s) => s.write(from),
            Stream::Secure(s) => s.write(from),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Stream::Plain(s) => s.flush(),
            Stream::Secure(s) => s.flush(),
        }
    }
}

fn connect(address: &Address, proxy: Option<&Proxy>, wait: Duration) -> Result<Stream> {
    let (host, port) = proxy.map_or((&address.host, address.port), |p| (&p.host, p.port));
    let trouble = |e: io::Error| OnTheWay(format!("could not reach {host}: {}", reason(&e)));
    let bare = host.trim_matches(['[', ']']);
    let places = (bare, port).to_socket_addrs().map_err(|_| {
        OnTheWay(format!("could not reach {host}: there is no site with that name, or this computer is offline"))
    })?;
    let mut last = io::Error::from(io::ErrorKind::NotFound);
    let mut found = None;
    for place in places {
        match TcpStream::connect_timeout(&place, CONNECT) {
            Ok(stream) => {
                found = Some(stream);
                break;
            }
            Err(e) => last = e,
        }
    }
    let Some(mut stream) = found else { return Err(trouble(last)) };
    let _ = stream.set_nodelay(true);
    stream.set_read_timeout(Some(wait)).and_then(|()| stream.set_write_timeout(Some(wait))).map_err(trouble)?;
    if !address.secure {
        return Ok(Stream::Plain(stream));
    }
    if let Some(proxy) = proxy {
        proxy.open_way(&mut stream, address)?;
    }
    let unsafe_site = |why: String| OnTheWay(format!("could not reach {} safely: {why}", address.host));
    let name = ServerName::try_from(address.host.trim_matches(['[', ']']).to_string()).map_err(|e| unsafe_site(e.to_string()))?;
    let mut secure = ClientConnection::new(trusted()?, name).map_err(|e| unsafe_site(e.to_string()))?;
    while secure.is_handshaking() {
        if let Err(e) = secure.complete_io(&mut stream) {
            // Trouble with the encryption itself, rather than with the connection.
            return Err(if e.kind() == io::ErrorKind::InvalidData { unsafe_site(e.to_string()) } else { unsafe_site(reason(&e)) });
        }
    }
    Ok(Stream::Secure(Box::new(StreamOwned::new(secure, stream))))
}

/// Whom to trust. Worked out once.
fn trusted() -> Result<Arc<ClientConfig>> {
    static CONFIG: OnceLock<Arc<ClientConfig>> = OnceLock::new();
    if let Some(config) = CONFIG.get() {
        return Ok(config.clone());
    }
    let mut roots = RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
    if let Some(file) = std::env::var_os("SSL_CERT_FILE").filter(|f| !f.is_empty()) {
        let extra = CertificateDer::pem_file_iter(&file)
            .map_err(|e| OnTheWay(format!("could not read SSL_CERT_FILE ({}): {e}", file.display())))?;
        roots.add_parsable_certificates(extra.flatten());
    }
    // The newer choice needs a C compiler for every system Ritsu builds for.
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| OnTheWay(e.to_string()))?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(CONFIG.get_or_init(|| Arc::new(config)).clone())
}

// ---- proxies

struct Proxy {
    host: String,
    port: u16,
    login: Option<String>,
}

fn proxy_for(address: &Address) -> Result<Option<Proxy>> {
    let variable = |names: &[&str]| names.iter().find_map(|n| std::env::var(n).ok().filter(|v| !v.is_empty()));
    let skipped = variable(&["no_proxy", "NO_PROXY"]).unwrap_or_default();
    let host = &address.host;
    let skip = skipped.split(',').map(str::trim).filter(|s| !s.is_empty()).any(|s| {
        let s = s.trim_start_matches("*.").trim_start_matches('.').to_ascii_lowercase();
        s == "*" || *host == s || host.ends_with(&format!(".{s}"))
    });
    // HTTP_PROXY in capitals is left out on purpose: web servers can let a visitor set it.
    let named = if address.secure { ["https_proxy", "HTTPS_PROXY"] } else { ["http_proxy", "http_proxy"] };
    let Some(url) = variable(&named).or_else(|| variable(&["all_proxy", "ALL_PROXY"])).filter(|_| !skip) else {
        return Ok(None);
    };
    let wrong = || OnTheWay("this computer's proxy setting is one Ritsu can't use; it has to look like http://name:port".into());
    let rest = url.strip_prefix("http://").unwrap_or(&url);
    if rest.contains("://") {
        return Err(wrong());
    }
    let (login, place) = rest.rsplit_once('@').map_or((None, rest), |(login, place)| (Some(login), place));
    let place = Address::read(&format!("http://{place}")).map_err(|_| wrong())?;
    let login = login.map(|l| format!("Basic {}", base64(&unescape(l))));
    Ok(Some(Proxy { host: place.host, port: place.port, login }))
}

impl Proxy {
    /// Ask the proxy to connect us to a site and then only pass bytes on.
    fn open_way(&self, stream: &mut TcpStream, to: &Address) -> Result<()> {
        let trouble = |e: io::Error| OnTheWay(format!("could not reach {}: {}", self.host, reason(&e)));
        let place = to.name_and_port();
        let login = self.login.as_ref().map_or(String::new(), |l| format!("Proxy-Authorization: {l}\r\n"));
        stream.write_all(format!("CONNECT {place} HTTP/1.1\r\nHost: {place}\r\n{login}\r\n").as_bytes()).map_err(trouble)?;
        // One byte at a time, so that nothing of what follows is swallowed.
        let mut answer = Vec::new();
        while !answer.ends_with(b"\r\n\r\n") {
            let mut byte = [0];
            stream.read_exact(&mut byte).map_err(trouble)?;
            answer.push(byte[0]);
            if answer.len() > 64 * 1024 {
                break;
            }
        }
        let answer = String::from_utf8_lossy(&answer);
        let first = answer.lines().next().unwrap_or("");
        match first.split(' ').nth(1) {
            Some(status) if status.starts_with('2') => Ok(()),
            _ => Err(OnTheWay(format!("could not reach {}: this computer's proxy answered {first:?}", to.host))),
        }
    }
}

pub fn unescape(text: &str) -> Vec<u8> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        let code = bytes.get(at + 1..at + 3).and_then(|d| std::str::from_utf8(d).ok()).and_then(|d| u8::from_str_radix(d, 16).ok());
        match (bytes[at], code) {
            (b'%', Some(byte)) => {
                out.push(byte);
                at += 3;
            }
            (byte, _) => {
                out.push(byte);
                at += 1;
            }
        }
    }
    out
}

fn base64(bytes: &[u8]) -> String {
    const LETTERS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for three in bytes.chunks(3) {
        let bits = three.iter().fold(0u32, |n, b| n << 8 | u32::from(*b)) << (8 * (3 - three.len()));
        for i in 0..4 {
            let letter = LETTERS[(bits >> (18 - 6 * i)) as usize & 63] as char;
            out.push(if i <= three.len() { letter } else { '=' });
        }
    }
    out
}

// ---- answers

fn strange(what: &str) -> io::Error {
    io::Error::other(format!("it gave an answer that makes no sense ({what})"))
}

fn read_line(from: &mut impl BufRead) -> io::Result<String> {
    let mut line = Vec::new();
    from.take(64 * 1024).read_until(b'\n', &mut line)?;
    if line.pop() != Some(b'\n') {
        return Err(if line.is_empty() { io::ErrorKind::UnexpectedEof.into() } else { strange("a line without an end") });
    }
    if line.last() == Some(&b'\r') {
        line.pop();
    }
    Ok(String::from_utf8_lossy(&line).into_owned())
}

fn receive(from: &mut impl BufRead, method: &str, most: u64) -> io::Result<(Answer, Headers)> {
    loop {
        let first = read_line(from)?;
        let mut parts = first.splitn(3, ' ');
        let is_http = parts.next().is_some_and(|v| v.starts_with("HTTP/1."));
        let status = parts.next().and_then(|s| s.parse::<u16>().ok()).filter(|s| is_http && (100..1000).contains(s));
        let Some(status) = status else { return Err(strange("not HTTP")) };
        let reason = parts.next().unwrap_or("").trim().to_string();
        let mut headers = Headers::new();
        loop {
            let line = read_line(from)?;
            if line.is_empty() {
                break;
            }
            if headers.len() > 1000 {
                return Err(strange("too many headers"));
            }
            if let Some((name, value)) = line.split_once(':') {
                headers.push((name.trim().into(), value.trim().into()));
            }
        }
        // "Go on" and similar come before the real answer.
        if status < 200 && status != 101 {
            continue;
        }
        let (body, cut) = if method == "HEAD" || matches!(status, 101 | 204 | 304) { (Vec::new(), false) } else { read_body(from, &headers, most)? };
        return Ok((Answer { status, reason, body: String::from_utf8_lossy(&body).into_owned(), cut }, headers));
    }
}

fn read_body(from: &mut impl BufRead, headers: &Headers, most: u64) -> io::Result<(Vec<u8>, bool)> {
    let mut body = Vec::new();
    // Where to stop reading, if that comes before what is too big anyway.
    let stop = (most > 0 && most < BIGGEST).then_some(most);
    let too_big = || io::Error::other("its answer is bigger than 1 GB");
    if find(headers, "transfer-encoding").is_some_and(|t| t.to_ascii_lowercase().contains("chunked")) {
        loop {
            let line = read_line(from)?;
            let digits = line.split(';').next().unwrap_or("").trim();
            let size = u64::from_str_radix(digits, 16).map_err(|_| strange("a piece without a size"))?;
            if size == 0 {
                while !read_line(from)?.is_empty() {}
                return Ok((body, false));
            }
            if let Some(stop) = stop.filter(|stop| size > stop - body.len() as u64) {
                let left = stop - body.len() as u64;
                exactly(from, left, &mut body)?;
                return Ok((body, true));
            }
            if size > BIGGEST || body.len() as u64 + size > BIGGEST {
                return Err(too_big());
            }
            exactly(from, size, &mut body)?;
            if !read_line(from)?.is_empty() {
                return Err(strange("a piece of the wrong size"));
            }
        }
    }
    if let Some(length) = find(headers, "content-length") {
        let length = length.parse().map_err(|_| strange("a length that is not a number"))?;
        if let Some(stop) = stop.filter(|stop| length > *stop) {
            exactly(from, stop, &mut body)?;
            return Ok((body, true));
        }
        if length > BIGGEST {
            return Err(too_big());
        }
        exactly(from, length, &mut body)?;
        return Ok((body, false));
    }
    if let Some(stop) = stop {
        from.take(stop + 1).read_to_end(&mut body)?;
        let cut = body.len() as u64 > stop;
        body.truncate(stop as usize);
        return Ok((body, cut));
    }
    from.take(BIGGEST + 1).read_to_end(&mut body)?;
    if body.len() as u64 > BIGGEST { Err(too_big()) } else { Ok((body, false)) }
}

/// Read this many bytes, taking memory only as they arrive.
fn exactly(from: &mut impl BufRead, size: u64, into: &mut Vec<u8>) -> io::Result<()> {
    let got = from.take(size).read_to_end(into)? as u64;
    if got < size { Err(io::ErrorKind::UnexpectedEof.into()) } else { Ok(()) }
}
