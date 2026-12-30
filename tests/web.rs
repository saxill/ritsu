//! Programs that answer on the web: "page", "post" and "serve on".
mod common;

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::process::{Child, ChildStdout, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use std::{fs, thread};

use common::{answer, program, serve};

/// A program that is serving, until the test ends.
struct Site {
    child: Child,
    port: u16,
    out: BufReader<ChildStdout>,
    err: Arc<Mutex<String>>,
    folder: std::path::PathBuf,
}

impl Drop for Site {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let err = self.err.lock().unwrap().clone();
        assert!(!err.contains("memory:"), "a page left memory behind: {err}");
    }
}

struct Said {
    status: u16,
    head: String,
    bytes: Vec<u8>,
}

impl Said {
    fn header(&self, name: &str) -> &str {
        let found = self.head.lines().filter_map(|l| l.split_once(':')).find(|(n, _)| n.eq_ignore_ascii_case(name));
        found.map_or("", |(_, v)| v.trim())
    }

    fn body(&self) -> &str {
        std::str::from_utf8(&self.bytes).unwrap()
    }
}

fn site(code: &str) -> Site {
    site_with(code, &[])
}

fn site_with(code: &str, variables: &[(&str, &str)]) -> Site {
    let mut command = program(&format!("{code}\nserve on 0\n"));
    let folder = std::path::PathBuf::from(command.get_program()).with_extension("folder");
    let _ = fs::remove_dir_all(&folder);
    fs::create_dir_all(&folder).unwrap();
    command.envs(variables.iter().copied()).current_dir(&folder).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = command.spawn().unwrap();
    let err = Arc::new(Mutex::new(String::new()));
    let (seen, stream) = (err.clone(), child.stderr.take().unwrap());
    thread::spawn(move || {
        for line in BufReader::new(stream).lines().map_while(Result::ok) {
            *seen.lock().unwrap() += &(line + "\n");
        }
    });
    let mut out = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    out.read_line(&mut line).unwrap();
    let port = line.trim().rsplit(':').next().and_then(|p| p.parse().ok()).unwrap_or_else(|| panic!("no address: {line:?} {}", err.lock().unwrap()));
    Site { child, port, out, err, folder }
}

/// The next answer on a connection.
fn receive(from: &mut BufReader<TcpStream>, has_body: bool) -> Option<Said> {
    let mut head = String::new();
    loop {
        let mut line = String::new();
        if from.read_line(&mut line).ok()? == 0 {
            return None;
        }
        if line == "\r\n" {
            break;
        }
        head += &line;
    }
    let status = head.split(' ').nth(1)?.parse().ok()?;
    let mut said = Said { status, head, bytes: Vec::new() };
    let length = said.header("content-length").parse().unwrap_or(0);
    if has_body {
        said.bytes = vec![0; length];
        from.read_exact(&mut said.bytes).ok()?;
    }
    Some(said)
}

impl Site {
    fn connect(&self) -> TcpStream {
        let stream = TcpStream::connect(("127.0.0.1", self.port)).unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        stream
    }

    /// Exactly these bytes, and the first answer to them.
    fn raw(&self, bytes: &[u8]) -> Said {
        let mut stream = self.connect();
        stream.write_all(bytes).unwrap();
        receive(&mut BufReader::new(stream), true).expect("an answer")
    }

    fn ask(&self, method: &str, path: &str, headers: &str, body: &str) -> Said {
        let length = if method == "GET" { String::new() } else { format!("Content-Length: {}\r\n", body.len()) };
        self.raw(format!("{method} {path} HTTP/1.1\r\nHost: localhost:{}\r\nConnection: close\r\n{headers}{length}\r\n{body}", self.port).as_bytes())
    }

    fn get(&self, path: &str) -> Said {
        self.ask("GET", path, "", "")
    }

    fn form(&self, path: &str, body: &str) -> Said {
        self.ask("POST", path, "Content-Type: application/x-www-form-urlencoded\r\n", body)
    }

    fn json(&self, path: &str, body: &str) -> Said {
        self.ask("POST", path, "Content-Type: application/json\r\n", body)
    }

    fn err(&self) -> String {
        thread::sleep(Duration::from_millis(100));
        self.err.lock().unwrap().clone()
    }
}

#[test]
fn pages_are_found_by_their_address() {
    let site = site(
        r#"
page "/":
    return "home"

page "/hello/{name}":
    return "Hello " + name

page "/hello/me":
    return "that is me"

page "/users/{id is int}/posts/{post is int}":
    return f"{id + 1} {post}"

page "/files/{path...}":
    return path
"#,
    );
    let home = site.get("/");
    assert_eq!((home.status, home.body()), (200, "home"));
    assert_eq!(home.header("content-type"), "text/plain; charset=utf-8");
    assert_eq!(home.header("x-content-type-options"), "nosniff");
    assert!(home.header("date").ends_with(" GMT"), "{}", home.head);
    assert_eq!(site.get("/hello/Zo%C3%AB%20B").body(), "Hello Zoë B");
    assert_eq!(site.get("/hello/me").body(), "that is me");
    assert_eq!(site.get("/users/41/posts/7").body(), "42 7");
    assert_eq!(site.get("/files/a/b%20c.txt").body(), "a/b c.txt");
    for missing in ["/nothing", "/hello", "/hello/", "/hello/a/b", "/users/x/posts/7", "/users/9999999999999999999/posts/1", "/files", "/files/"] {
        assert_eq!(site.get(missing).status, 404, "{missing}");
    }
    // Something a page is given never leads out of a folder.
    for sly in ["/files/../x", "/files/a/%2e%2e/x", "/files/a%2F..%2Fx", "/hello/..", "/hello/a%2Fb", "/hello/a%5Cb", "/hello/a%00b", "/files//x"] {
        assert_eq!(site.get(sly).status, 404, "{sly}");
    }
    assert_eq!(site.get("/hello/%ff").status, 400);
    assert_eq!(site.get("/hello/me/").status, 308);
    assert_eq!(site.get("/hello/me/").header("location"), "/hello/me");
}

#[test]
fn inputs_come_from_the_address_a_form_or_json() {
    let site = site(
        r#"
group City(name is str, temp is int)

page "/search"(q is str, count is int = 10, loud is bool = False, tag is list[str] = []):
    return f"{q}|{count}|{loud}|{tag}"

post "/search"(q is str, count is int = 10, loud is bool = False, tag is list[str] = []):
    return f"{q}|{count}|{loud}|{tag}"

post "/cities/{id is int}"(city is City, scale is float = 1.0):
    return f"{id} {city.name} {city.temp * scale}"
"#,
    );
    assert_eq!(site.get("/search?q=a+b%26c&count=3&loud&tag=x&tag=y").body(), "a b&c|3|True|[\"x\", \"y\"]");
    assert_eq!(site.get("/search?q=&other=1").body(), "|10|False|[]");
    assert_eq!(site.get("/search?q=x&count=").body(), "x|10|False|[]", "an empty number was left out");
    assert_eq!(site.form("/search", "q=line+1%0D%0Aline+2&loud=on&count=+4+").body(), "line 1\nline 2|4|True|[]");
    assert_eq!(site.json("/search", r#"{"q": "é", "tag": ["a"], "loud": false}"#).body(), "é|10|False|[\"a\"]");
    assert_eq!(site.ask("POST", "/search?count=5", "Content-Type: application/json; charset=utf-8\r\n", r#"{"q": "a"}"#).body(), "a|5|False|[]");
    assert_eq!(site.json("/cities/3", r#"{"city": {"name": "Leh", "temp": 4}, "scale": 0.5}"#).body(), "3 Leh 2.0");
    assert_eq!(site.form("/cities/3", "city=%7B%22name%22%3A%22Leh%22%2C%22temp%22%3A4%7D").body(), "3 Leh 4.0", "a group in a form is JSON");

    let multipart = "--XX\r\nContent-Disposition: form-data; name=\"q\"\r\n\r\ntwo\r\nlines\r\n--XX\r\nContent-Disposition: form-data; name=\"tag\"; filename=\"a.txt\"\r\nContent-Type: text/plain\r\n\r\nin a file\r\n--XX--\r\n";
    let said = site.ask("POST", "/search", "Content-Type: multipart/form-data; boundary=XX\r\n", multipart);
    assert_eq!(said.body(), "two\nlines|10|False|[\"in a file\"]");

    for (path, why) in [
        ("/search", "q is missing"),
        ("/search?q=a&count=many", "count is \"many\", not a whole number"),
        ("/search?q=a&loud=maybe", "loud is \"maybe\", not true or false"),
        ("/search?q=a&q=b", "q is there twice"),
        ("/search?q=%ff", "the address is not proper text"),
    ] {
        let said = site.get(path);
        assert_eq!((said.status, said.body()), (400, why), "{path}");
    }
    let said = site.json("/cities/3", r#"{"city": {"name": "Leh"}}"#);
    assert_eq!((said.status, said.body()), (400, "city has no \"temp\""));
    let said = site.json("/search", r#"{"q": 5}"#);
    assert_eq!((said.status, said.body()), (400, "q is 5, not a str"));
    let said = site.json("/search", "{\"q\": ");
    assert_eq!(said.status, 400);
    assert_eq!(site.json("/search", "[1]").status, 400);
    assert_eq!(site.ask("POST", "/search", "Content-Type: image/png\r\n", "x").status, 415);
    assert_eq!(site.err(), "", "a visitor's mistake is not the program's");
}

#[test]
fn what_a_page_gives_back() {
    let site = site(
        r#"
group City(name is str, temp is float)

page "/city" -> City:
    return City("Leh", 4)

page "/list":
    return [1, 2]

page "/yes":
    return True

page "/style.css":
    return "p { color: red }"

page "/web":
    return h"<p>{"<b>"}</p>"

page "/raw":
    return html("<b>")

post "/nothing":
    print("done")

put "/thing"(a is int):
    return a

delete "/thing":
    return "gone"
"#,
    );
    let city = site.get("/city");
    assert_eq!((city.header("content-type"), city.body()), ("application/json", r#"{"name": "Leh", "temp": 4.0}"#));
    assert_eq!(site.get("/list").body(), "[1, 2]");
    assert_eq!(site.get("/yes").body(), "true");
    assert_eq!(site.get("/style.css").header("content-type"), "text/css; charset=utf-8");
    let web = site.get("/web");
    assert_eq!((web.header("content-type"), web.body()), ("text/html; charset=utf-8", "<p>&lt;b&gt;</p>"));
    assert_eq!(site.get("/raw").body(), "<b>");
    let browser = site.ask("GET", "/web", "Accept: text/html,application/xhtml+xml,*/*;q=0.8\r\n", "");
    assert!(browser.body().starts_with("<!doctype html>\n<meta charset=\"utf-8\">\n<meta name=\"viewport\""), "{}", browser.body());
    assert!(browser.body().ends_with("\n<p>&lt;b&gt;</p>"), "{}", browser.body());

    let nothing = site.form("/nothing", "");
    assert_eq!((nothing.status, nothing.body()), (204, ""));
    assert_eq!(site.ask("PUT", "/thing", "Content-Type: application/json\r\n", "{\"a\": 5}").body(), "5");
    assert_eq!(site.ask("DELETE", "/thing", "", "").body(), "gone");

    let wrong = site.get("/thing");
    assert_eq!((wrong.status, wrong.header("allow")), (405, "PUT, DELETE, OPTIONS"));
    let options = site.ask("OPTIONS", "/city", "", "");
    assert_eq!((options.status, options.header("allow")), (204, "GET, HEAD, OPTIONS"));

    let mut stream = site.connect();
    write!(stream, "HEAD /city HTTP/1.1\r\nHost: localhost\r\n\r\nGET /yes HTTP/1.1\r\nHost: localhost\r\n\r\n").unwrap();
    let mut stream = BufReader::new(stream);
    let head = receive(&mut stream, false).unwrap();
    assert_eq!((head.status, head.header("content-length")), (200, "28"));
    assert_eq!(receive(&mut stream, true).unwrap().body(), "true", "a connection is used again");
}

#[test]
fn a_failure_ends_only_one_page() {
    let mut site = site(
        r#"
func third(xs is list[int]) -> int:
    kept = xs + [1]
    return kept[3]

page "/bad"(name is str):
    print("looking for", name)
    text = name * 3
    return third([len(text)])

page "/good":
    return "fine"
"#,
    );
    let bad = site.get("/bad?name=x");
    assert_eq!((bad.status, bad.body()), (500, "Something went wrong here."));
    assert_eq!(site.get("/good").body(), "fine");
    let err = site.err();
    assert!(err.contains("position 3") && err.contains("line 4"), "{err}");
    assert!(err.contains("GET /bad"), "{err}");
    assert!(!err.contains("name=x"), "what a visitor wrote can be a secret: {err}");
    let mut line = String::new();
    site.out.read_line(&mut line).unwrap();
    assert_eq!(line, "looking for x\n");
}

#[test]
fn pages_can_stop_early_and_say_more() {
    let site = site(
        r#"
func user(id is int) -> str:
    names = ["ada", "bo"]
    if id >= len(names):
        http.stop(404, f"there is no user {id}")
    return names[id]

page "/users/{id is int}":
    kept = [user(id)]
    try:
        kept.add(user(id + 1))
    except why:
        kept.add(why)
    return kept

post "/login"(name is str):
    http.set_cookie("name", name, 30)
    http.redirect("/me")

page "/me":
    name = http.cookie("name")
    if name == "":
        http.stop(401)
    return "you are " + name

post "/logout":
    http.set_cookie("name", "")
    http.set_header("X-Bye", "yes")
    http.set_status(202)
    return "bye"

post "/raw":
    return http.header("X-Kind") + ":" + http.body()

page "/teapot":
    parallel:
        a = user(0)
        b = user(9)
    return a + b

page "/json":
    http.stop(400, (error = "no", codes = [1]))

page "/html":
    http.stop(410, h"<b>gone</b>")

page "/feed":
    http.set_header("Content-Type", "application/rss+xml")
    return "<rss/>"
"#,
    );
    assert_eq!(site.get("/users/0").body(), r#"["ada", "bo"]"#);
    let missing = site.get("/users/1");
    assert_eq!((missing.status, missing.body()), (404, "there is no user 2"), "a \"try\" does not catch this");
    assert_eq!(site.get("/users/5").body(), "there is no user 5");

    let login = site.form("/login", "name=Zo%C3%AB%3B+B");
    assert_eq!((login.status, login.header("location")), (303, "/me"));
    assert_eq!(login.header("set-cookie"), "name=Zo%C3%AB%3B%20B; Path=/; HttpOnly; SameSite=Lax; Max-Age=2592000");
    assert_eq!(site.ask("GET", "/me", "Cookie: a=b; name=Zo%C3%AB%3B%20B\r\n", "").body(), "you are Zoë; B");
    let nobody = site.get("/me");
    assert_eq!((nobody.status, nobody.body()), (401, "Unauthorized"));
    let logout = site.form("/logout", "");
    assert_eq!((logout.status, logout.header("x-bye")), (202, "yes"));
    assert!(logout.header("set-cookie").ends_with("Max-Age=0"), "{}", logout.head);

    let raw = site.ask("POST", "/raw", "X-Kind: a\r\nContent-Type: image/x\r\n", "any {thing");
    assert_eq!(raw.body(), "a:any {thing");
    assert_eq!((site.get("/teapot").status, site.get("/teapot").body()), (404, "there is no user 9"));
    let json = site.get("/json");
    assert_eq!((json.status, json.header("content-type"), json.body()), (400, "application/json", r#"{"error": "no", "codes": [1]}"#));
    let html = site.get("/html");
    assert_eq!((html.status, html.header("content-type"), html.body()), (410, "text/html; charset=utf-8", "<b>gone</b>"));
    assert_eq!(site.get("/feed").header("content-type"), "application/rss+xml");
    assert_eq!(site.err(), "");
}

#[test]
fn files_are_sent_as_they_are() {
    let site = site(
        r#"
page "/static/{path...}":
    http.file("public", path)

page "/any"(name is str):
    http.file("public", name)

page "/index":
    return html(file.read("public/index.html"))
"#,
    );
    let public = site.folder.join("public");
    fs::create_dir_all(public.join("img")).unwrap();
    fs::write(public.join("img/dot.png"), [137, 80, 78, 71, 0, 255]).unwrap();
    fs::write(public.join("index.html"), "<p>hi</p>").unwrap();
    fs::write(public.join(".secret"), "x").unwrap();
    fs::write(site.folder.join("secret.txt"), "x").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(site.folder.join("secret.txt"), public.join("link.txt")).unwrap();

    let dot = site.get("/static/img/dot.png");
    assert_eq!((dot.status, dot.header("content-type"), &dot.bytes[..]), (200, "image/png", &[137, 80, 78, 71, 0, 255][..]));
    let again = site.ask("GET", "/static/img/dot.png", &format!("If-None-Match: {}\r\n", dot.header("etag")), "");
    assert_eq!((again.status, again.bytes.len()), (304, 0));
    let part = site.ask("GET", "/static/img/dot.png", "Range: bytes=1-2\r\n", "");
    assert_eq!((part.status, part.header("content-range"), &part.bytes[..]), (206, "bytes 1-2/6", &[80, 78][..]));
    let end = site.ask("GET", "/static/img/dot.png", "Range: bytes=-2\r\n", "");
    assert_eq!((end.status, &end.bytes[..]), (206, &[0, 255][..]));
    assert_eq!(site.ask("GET", "/static/img/dot.png", "Range: bytes=9-\r\n", "").status, 416);
    assert_eq!(site.get("/index").body(), "<p>hi</p>");
    for sly in ["../secret.txt", "img/../../secret.txt", "/etc/hosts", "", ".", "img", ".secret", "link.txt", "nothing.txt", "a%00b", "..%5Csecret.txt"] {
        assert_eq!(site.get(&format!("/any?name={sly}")).status, 404, "{sly}");
    }
    assert_eq!(site.err(), "");
}

#[test]
fn pages_that_change_files_run_one_at_a_time() {
    let slow = serve(|_| {
        thread::sleep(Duration::from_millis(400));
        answer("200 OK", "", "ok")
    });
    let site = site_with(
        r#"
func add_one() -> int:
    count = 0
    if file.exists("count.txt"):
        count = (file.read("count.txt") -> int)
    file.write("count.txt", (count + 1 -> str))
    return count + 1

page "/count":
    return add_one()

post "/slow"(url is str):
    print(http.get(url))
    return add_one()

page "/plain"(url is str):
    return http.get(url)
"#,
        &[],
    );
    let site = &site;
    thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| (0..25).for_each(|_| assert_eq!(site.get("/count").status, 200)));
        }
    });
    assert_eq!(site.get("/count").body(), "201", "none was lost");

    // While one waits for another site, the others go on.
    let start = Instant::now();
    thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| assert_eq!(site.form("/slow", &format!("url=http://127.0.0.1:{slow}")).status, 200));
        }
        scope.spawn(|| assert_eq!(site.get("/count").status, 200));
    });
    assert!(start.elapsed() < Duration::from_secs(3), "{:?}", start.elapsed());
    assert_eq!(site.get("/count").body(), "207");
}

#[test]
fn a_program_can_open_its_own_pages() {
    let site = site(
        r#"
page "/small":
    if file.exists("x"):
        return "there"
    return "gone"

post "/big"(port is int):
    file.write("x", "1")
    parallel:
        a = http.get(f"http://127.0.0.1:{port}/small")
        b = http.get(f"http://127.0.0.1:{port}/small")
    file.delete("x")
    return a + b + http.get(f"http://127.0.0.1:{port}/small")
"#,
    );
    let said = site.form("/big", &format!("port={}", site.port));
    assert_eq!((said.status, said.body()), (200, "theretheregone"));
}

#[test]
fn other_sites_cannot_act_for_a_visitor() {
    let site = site(
        r#"
page "/":
    return "home"

post "/pay":
    return "paid"
"#,
    );
    let port = site.port;
    let from = |headers: &str| site.ask("POST", "/pay", headers, "").status;
    assert_eq!(from(""), 200);
    assert_eq!(from("Sec-Fetch-Site: same-origin\r\n"), 200);
    assert_eq!(from("Sec-Fetch-Site: none\r\n"), 200);
    assert_eq!(from(&format!("Origin: http://localhost:{port}\r\n")), 200);
    assert_eq!(from("Sec-Fetch-Site: cross-site\r\n"), 403);
    assert_eq!(from("Sec-Fetch-Site: same-site\r\n"), 403);
    assert_eq!(from("Origin: https://evil.example\r\n"), 403);
    assert_eq!(from("Origin: null\r\n"), 403);
    assert_eq!(site.ask("GET", "/", "Sec-Fetch-Site: cross-site\r\n", "").status, 200, "a link from elsewhere is fine");

    // A site whose name was pointed at this computer.
    let host = |host: &str| site.raw(format!("GET / HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n").as_bytes()).status;
    assert_eq!(host("localhost"), 200);
    assert_eq!(host(&format!("127.0.0.1:{port}")), 200);
    assert_eq!(host(&format!("[::1]:{port}")), 200);
    assert_eq!(host("evil.example"), 421);
    assert_eq!(host("localhost.evil.example"), 421);
}

#[test]
fn broken_and_hostile_requests() {
    let site = site(
        r#"
page "/":
    return "home"

post "/size"(text is str = ""):
    return len(text) + len(http.body())
"#,
    );
    let raw = |text: &str| site.raw(text.as_bytes()).status;
    assert_eq!(raw("GET / HTTP/1.1\r\n\r\n"), 400, "no host");
    assert_eq!(raw("GET / HTTP/1.1\r\nHost: localhost\r\nHost: localhost\r\n\r\n"), 400);
    assert_eq!(raw("GET / HTTP/1.0\r\n\r\n"), 200, "the old version has no host");
    assert_eq!(raw("GET /\r\n\r\n"), 400);
    assert_eq!(raw("hello\r\n\r\n"), 400);
    assert_eq!(raw("GET / HTTP/2.0\r\nHost: localhost\r\n\r\n"), 505);
    assert_eq!(raw("BREW / HTTP/1.1\r\nHost: localhost\r\n\r\n"), 501);
    assert_eq!(raw("GET  / HTTP/1.1\r\nHost: localhost\r\n\r\n"), 400);
    assert_eq!(raw("GET / HTTP/1.1\r\nHost : localhost\r\n\r\n"), 400);
    assert_eq!(raw("GET / HTTP/1.1\r\nHost: localhost\r\n folded: x\r\n\r\n"), 400);
    assert_eq!(raw("GET / HTTP/1.1\r\nHost: localhost\r\nX: a\rb\r\n\r\n"), 400);
    assert_eq!(raw("GET http://localhost/ HTTP/1.1\r\nHost: localhost\r\n\r\n"), 200);
    assert_eq!(raw("GET /%zz HTTP/1.1\r\nHost: localhost\r\n\r\n"), 400);
    assert_eq!(raw("POST /size HTTP/1.1\r\nHost: localhost\r\nContent-Length: 1\r\nContent-Length: 2\r\n\r\nab"), 400);
    assert_eq!(raw("POST /size HTTP/1.1\r\nHost: localhost\r\nContent-Length: +1\r\n\r\na"), 400);
    assert_eq!(raw("POST /size HTTP/1.1\r\nHost: localhost\r\nContent-Length: 5\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n"), 400);
    assert_eq!(raw("POST /size HTTP/1.1\r\nHost: localhost\r\nTransfer-Encoding: gzip, chunked\r\n\r\n0\r\n\r\n"), 501);
    assert_eq!(raw("POST /size HTTP/1.1\r\nHost: localhost\r\nContent-Length: 99999999999\r\n\r\n"), 413);
    assert_eq!(raw(&format!("GET /{} HTTP/1.1\r\nHost: localhost\r\n\r\n", "a".repeat(100_000))), 431);
    assert_eq!(raw(&format!("GET / HTTP/1.1\r\nHost: localhost\r\n{}\r\n", "A: b\r\n".repeat(500))), 431);
    let deep = site.json("/size", &format!("{{\"text\": {}", "[".repeat(200_000)));
    assert_eq!(deep.status, 400);

    let chunked = site.raw(b"POST /size HTTP/1.1\r\nHost: localhost\r\nContent-Type: text/x\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\nA;x=y\r\n0123456789\r\n0\r\nX: y\r\n\r\n");
    assert_eq!(chunked.body(), "13");
    let mut stream = site.connect();
    stream.write_all(b"POST /size HTTP/1.1\r\nHost: localhost\r\nContent-Type: text/x\r\nExpect: 100-continue\r\nContent-Length: 4\r\n\r\n").unwrap();
    let mut stream = BufReader::new(stream);
    assert_eq!(receive(&mut stream, false).unwrap().status, 100);
    stream.get_mut().write_all(b"abcd").unwrap();
    assert_eq!(receive(&mut stream, true).unwrap().body(), "4");
    let big = "x".repeat(3_000_000);
    assert_eq!(site.form("/size", &format!("text={big}")).body(), "6000005");

    // Someone who says nothing does not keep the others waiting.
    let silent: Vec<TcpStream> = (0..20).map(|_| site.connect()).collect();
    assert_eq!(site.get("/").body(), "home");
    drop(silent);
    assert_eq!(site.err(), "");
}

#[test]
fn agents_answer_in_pages() {
    let model = serve(|request| {
        let count = request.body.matches("\"role\"").count();
        let say = format!(r#"{{"id":"m","type":"message","role":"assistant","content":[{{"type":"text","text":"<answer {count}>"}}],"stop_reason":"end_turn"}}"#);
        answer("200 OK", "", &say)
    });
    let address = format!("http://127.0.0.1:{model}");
    let site = site_with(
        r#"
agent helper:
    "Be brief."
    model: "claude-opus-5-6"

page "/":
    return h'<form method="post"><input name="text"></form>'

post "/"(text is str, talk is helper = helper()):
    said = talk.ask(text)
    return h"""
        <p>{said}</p>
        <form method="post"><input name="text"><input type="hidden" name="talk" value="{(talk -> str)}"></form>
        """
"#,
        &[("ANTHROPIC_BASE_URL", &address), ("ANTHROPIC_API_KEY", "test-key")],
    );
    let first = site.form("/", "text=hi");
    assert!(first.body().contains("<p>&lt;answer 1&gt;</p>"), "{}", first.body());
    let saved = first.body().split("value=\"").nth(1).unwrap().split('"').next().unwrap();
    let saved = saved.replace("&quot;", "\"").replace("&lt;", "<").replace("&gt;", ">").replace("&#39;", "'").replace("&amp;", "&");
    let saved: String = saved.bytes().map(|b| format!("%{b:02X}")).collect();
    let second = site.form("/", &format!("text=more&talk={saved}"));
    assert!(second.body().contains("<p>&lt;answer 3&gt;</p>"), "{}", second.body());
}

#[test]
fn an_address_that_is_taken() {
    let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = taken.local_addr().unwrap().port();
    let serve = |place: &str| {
        let done = program(&format!("page \"/\":\n    return \"hi\"\nserve on {place}\n")).output().unwrap();
        (done.status.code(), String::from_utf8(done.stderr).unwrap())
    };
    let (status, err) = serve(&port.to_string());
    assert!(status == Some(1) && err.contains(&format!("can't serve on port {port}: another program is using it")), "{err}");
    assert!(serve("99999").1.contains("99999 is not a port; use a number from 1 to 65535"));
    assert!(serve("\"8080\"").1.contains("write the port without quotes, like serve on 8080"));
    for wrong in ["nowhere", "example.com:80", ""] {
        let err = serve(&format!("{wrong:?}")).1;
        assert!(err.contains(&format!("{wrong:?} is not an address to serve on; write it like \"0.0.0.0:8080\"")), "{err}");
    }
}

#[test]
fn the_examples_are_right() {
    let example = |name: &str| fs::read_to_string(format!("{}/examples/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap().replace("\nserve on 8080", "");
    let site = site(&example("web_todo.rit"));
    assert!(site.get("/").body().contains("<h1>0 to do</h1>"));
    assert_eq!(site.form("/tasks", "text=a+%3Cb%3E").header("location"), "/");
    assert_eq!(site.form("/tasks", "text=c").status, 303);
    assert_eq!(site.form("/tasks/0/toggle", "").status, 303);
    assert_eq!(site.form("/tasks/2/toggle", "").status, 404);
    let page = site.get("/");
    assert!(page.body().contains("<h1>1 to do</h1>") && page.body().contains("</button> a &lt;b&gt;\n"), "{}", page.body());
    assert_eq!(fs::read_to_string(site.folder.join("todo.json")).unwrap(), r#"[{"text": "a <b>", "done": true}, {"text": "c", "done": false}]"#);

    let model = serve(|request| {
        let count = request.body.matches("\"role\"").count();
        answer("200 OK", "", &format!(r#"{{"id":"m","type":"message","role":"assistant","content":[{{"type":"text","text":"answer {count}"}}],"stop_reason":"end_turn"}}"#))
    });
    let address = format!("http://127.0.0.1:{model}");
    let site = site_with(&example("web_chat.rit"), &[("ANTHROPIC_BASE_URL", &address), ("ANTHROPIC_API_KEY", "test-key")]);
    assert_eq!(site.form("/say", "text=hi").status, 303);
    assert_eq!(site.form("/say", "text=more").status, 303);
    let page = site.get("/");
    assert!(page.body().contains("<p><b>You:</b> hi</p><p><b>Claude:</b> answer 1</p><p><b>You:</b> more</p><p><b>Claude:</b> answer 3</p>"), "{}", page.body());
}
