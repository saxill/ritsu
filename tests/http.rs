//! Web requests, against small servers that run inside the test.
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::{fs, thread};

struct Request {
    line: String,
    headers: Vec<String>,
    body: String,
}

impl Request {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find_map(|h| {
            let (n, v) = h.split_once(':')?;
            n.eq_ignore_ascii_case(name).then(|| v.trim())
        })
    }
}

fn read(stream: &mut impl Read) -> Option<Request> {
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

fn answer(status: &str, headers: &str, body: &str) -> String {
    format!("HTTP/1.1 {status}\r\n{headers}Content-Length: {}\r\n\r\n{body}", body.len())
}

/// Answer every request with `respond`. Gives back the port.
fn serve(respond: impl Fn(Request) -> String + Send + 'static) -> u16 {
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

struct Ran {
    status: Option<i32>,
    out: String,
    err: String,
}

fn run(code: &str, variables: &[(&str, &str)]) -> Ran {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let name = format!("http{}", NEXT.fetch_add(1, Ordering::Relaxed));
    let base: PathBuf = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let (source, exe) = (base.with_extension("rit"), base.with_extension("exe"));
    fs::write(&source, code).unwrap();
    let built = Command::new(env!("CARGO_BIN_EXE_ritsu")).arg("build").arg(&source).arg("-o").arg(&exe).output().unwrap();
    assert!(built.status.success(), "{}", String::from_utf8_lossy(&built.stderr));
    let mut command = Command::new(&exe);
    for name in ["http_proxy", "https_proxy", "HTTP_PROXY", "HTTPS_PROXY", "all_proxy", "ALL_PROXY", "no_proxy", "NO_PROXY", "SSL_CERT_FILE"] {
        command.env_remove(name);
    }
    let done = command.env("RITSU_MEMORY", "1").envs(variables.iter().copied()).output().unwrap();
    let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    let ran = Ran { status: done.status.code(), out: text(&done.stdout), err: text(&done.stderr) };
    if ran.status == Some(0) {
        let counts: Vec<&str> = ran.err.trim().split(' ').collect();
        assert_eq!(counts[1], counts[3], "leaked: {}", ran.err);
    }
    ran
}

fn output(code: &str, port: u16) -> String {
    let ran = run(code, &[("SITE", &format!("http://localhost:{port}"))]);
    assert_eq!(ran.status, Some(0), "{}", ran.err);
    ran.out
}

#[test]
fn get_gives_the_page_and_asks_properly() {
    let port = serve(|r| {
        let seen = format!("{} | {} | {}", r.line, r.header("host").unwrap(), r.header("x-key").unwrap_or("none"));
        answer("200 OK", "", &seen)
    });
    let out = output("print(http.get(env(\"SITE\") + \"/a b/é?q=1#part\"))\nprint(http.get(env(\"SITE\"), [\"X-Key: secret\"]))\n", port);
    let host = format!("localhost:{port}");
    assert_eq!(out, format!("GET /a%20b/%C3%A9?q=1 HTTP/1.1 | {host} | none\nGET / HTTP/1.1 | {host} | secret\n"));
}

#[test]
fn json_goes_straight_into_a_group() {
    let port = serve(|_| answer("200 OK", "", r#"{"name": "Delhi", "main": {"temp": 31.5}, "more": [1]}"#));
    let out = output("w = http.get(env(\"SITE\")) -> (name is str, main is (temp is float))\nprint(w.name, w.main.temp)\n", port);
    assert_eq!(out, "Delhi 31.5\n");
}

#[test]
fn post_sends_groups_as_json_and_text_as_text() {
    let port = serve(|r| answer("200 OK", "", &format!("{} {} {}", r.line, r.header("content-type").unwrap(), r.body)));
    let out = output("s = env(\"SITE\")\nprint(http.post(s, (a = 1, b = \"é\")))\nprint(http.post(s, \"hi\"))\nprint(http.post(s, \"x\", [\"content-type: text/csv\"]))\n", port);
    let post = "POST / HTTP/1.1";
    assert_eq!(out, format!("{post} application/json {{\"a\": 1, \"b\": \"é\"}}\n{post} text/plain; charset=utf-8 hi\n{post} text/csv x\n"));
}

#[test]
fn every_way_of_ending_a_page_is_understood() {
    let port = serve(|r| match r.line.split(' ').nth(1).unwrap() {
        "/chunked" => "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n4;x=1\r\nabcd\r\nA\r\n0123456789\r\n0\r\nT: 1\r\n\r\n".into(),
        "/close" => "HTTP/1.0 200 OK\r\n\r\nuntil the end".into(),
        "/early" => format!("HTTP/1.1 100 Continue\r\n\r\n{}", answer("200 OK", "", "later")),
        _ => "HTTP/1.1 204 No Content\r\n\r\n".into(),
    });
    let out = output("s = env(\"SITE\")\nfor p in [\"/chunked\", \"/close\", \"/early\", \"/empty\"]:\n    print(\"[\" + http.get(s + p) + \"]\")\n", port);
    assert_eq!(out, "[abcd0123456789]\n[until the end]\n[later]\n[]\n");
}

#[test]
fn a_moved_page_is_followed_without_giving_away_secrets() {
    let other = serve(|r| answer("200 OK", "", &format!("{} auth={}", r.line, r.header("authorization").unwrap_or("none"))));
    let port = serve(move |r| match r.line.split(' ').nth(1).unwrap() {
        "/same" => answer("302 Found", "Location: /here?x=1\r\n", ""),
        "/away" => answer("307 Temporary Redirect", &format!("Location: http://127.0.0.1:{other}/\r\n"), ""),
        "/loop" => answer("301 Moved", "Location: /loop\r\n", ""),
        _ => answer("200 OK", "", &format!("{} auth={}", r.line, r.header("authorization").unwrap_or("none"))),
    });
    let code = "s = env(\"SITE\")\nh = [\"Authorization: k\"]\nprint(http.get(s + \"/same\", h))\nprint(http.get(s + \"/away\", h))\nprint(http.post(s + \"/same\", \"x\", h))\n";
    assert_eq!(output(code, port), "GET /here?x=1 HTTP/1.1 auth=k\nGET / HTTP/1.1 auth=none\nGET /here?x=1 HTTP/1.1 auth=k\n");
    let ran = run("print(http.get(env(\"SITE\") + \"/loop\"))\n", &[("SITE", &format!("http://localhost:{port}"))]);
    assert_eq!((ran.status, ran.err.lines().next().unwrap()), (Some(1), "line 1: localhost keeps sending this request somewhere else"));
}

#[test]
fn refusals_stop_the_program_unless_asked_about() {
    let port = serve(|_| answer("404 Not Found", "", "no such city"));
    let site = format!("http://localhost:{port}");
    let ran = run("x = 1\nprint(http.get(env(\"SITE\") + \"/x\"))\n", &[("SITE", &site)]);
    assert_eq!((ran.status, ran.err.as_str()), (Some(1), format!("line 2: {site}/x answered 404 Not Found: no such city\n").as_str()));
    let code = "r = http.request(\"DELETE\", env(\"SITE\"), [], \"\")\nprint(r.status, r.body)\n";
    assert_eq!(output(code, port), "404 no such city\n");
}

#[test]
fn an_unreachable_site_is_explained() {
    let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let site = format!("http://127.0.0.1:{port}");
    let ran = run("print(http.get(env(\"SITE\")))\n", &[("SITE", &site)]);
    assert_eq!(ran.status, Some(1));
    assert!(ran.err.starts_with("line 1: could not reach 127.0.0.1: "), "{}", ran.err);
    let ran = run("r = http.request(\"GET\", env(\"SITE\"), [], \"\")\nprint(r.status, len(r.body) > 0)\n", &[("SITE", &site)]);
    assert_eq!(ran.out, "0 True\n");
}

/// Answers over HTTPS with a certificate that only the test's own list trusts.
fn serve_https() -> u16 {
    use rustls::pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject};
    let certs = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/certs");
    let chain = vec![CertificateDer::from_pem_file(certs.join("server.pem")).unwrap()];
    let key = PrivateKeyDer::from_pem_file(certs.join("server.key")).unwrap();
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(chain, key)
        .unwrap();
    let config = Arc::new(config);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = rustls::StreamOwned::new(rustls::ServerConnection::new(config.clone()).unwrap(), stream.unwrap());
            if let Some(request) = read(&mut stream) {
                let _ = stream.write_all(answer("200 OK", "", &format!("secure {}", request.line)).as_bytes());
                stream.conn.send_close_notify();
                let _ = stream.flush();
            }
        }
    });
    port
}

#[test]
fn https_works_and_refuses_a_site_it_cannot_trust() {
    let port = serve_https();
    let ca = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/certs/ca.pem");
    let code = "print(http.get(env(\"SITE\")))\n";
    let site = format!("https://localhost:{port}");
    let ran = run(code, &[("SITE", &site), ("SSL_CERT_FILE", ca.to_str().unwrap())]);
    assert_eq!((ran.status, ran.out.as_str()), (Some(0), "secure GET / HTTP/1.1\n"), "{}", ran.err);
    // The same server, without being told to trust it.
    let ran = run(code, &[("SITE", &site)]);
    assert_eq!((ran.status, ran.out.as_str()), (Some(1), ""));
    assert!(ran.err.starts_with("line 1: could not reach localhost safely: "), "{}", ran.err);
    // Trusted, but the certificate is for another name.
    let ran = run(code, &[("SITE", &format!("https://127.0.0.1:{port}")), ("SSL_CERT_FILE", ca.to_str().unwrap())]);
    assert!(ran.status == Some(1) && ran.err.contains("could not reach 127.0.0.1 safely"), "{}", ran.err);
}

#[test]
fn a_proxy_is_used_when_the_computer_has_one() {
    let proxy = serve(|r| answer("200 OK", "", &format!("proxy saw {} {}", r.line, r.header("proxy-authorization").unwrap_or("none"))));
    let proxy = format!("http://user:pa%20ss@127.0.0.1:{proxy}");
    let code = "print(http.get(\"http://example.test/x\"))\n";
    assert_eq!(run(code, &[("http_proxy", &proxy)]).out, "proxy saw GET http://example.test/x HTTP/1.1 Basic dXNlcjpwYSBzcw==\n");
    let port = serve(|_| answer("200 OK", "", "direct"));
    let site = format!("http://localhost:{port}");
    let out = run("print(http.get(env(\"SITE\")))\n", &[("SITE", &site), ("http_proxy", &proxy), ("no_proxy", "example.org, localhost")]).out;
    assert_eq!(out, "direct\n");
}

#[test]
fn an_address_cannot_smuggle_in_extra_lines() {
    let ran = run("print(http.get(\"http://127.0.0.1:9/\", [\"A: b\\nEvil: 1\"]))\n", &[]);
    assert_eq!((ran.status, ran.err.as_str()), (Some(1), "line 1: a header can't have a line break in it\n"));
}
