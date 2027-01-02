//! The libraries that come with ritsu for making and using agents: files,
//! shell, web, agents and approval. Claude is a fake that runs in the test.
mod common;

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::{Arc, Mutex};

use common::{answer, serve};

/// A new folder with nothing in it.
fn folder(name: &str) -> PathBuf {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("libraries-{name}"));
    let _ = fs::remove_dir_all(&folder);
    fs::create_dir_all(&folder).unwrap();
    folder
}

/// Build `code` as main.ri in the folder. The program runs in that folder.
fn build(folder: &Path, code: &str) -> Command {
    fs::write(folder.join("main.ri"), code).unwrap();
    let exe = folder.with_extension("exe");
    let built = Command::new(env!("CARGO_BIN_EXE_ritsu")).arg("build").arg("main.ri").arg("-o").arg(&exe).current_dir(folder).output().unwrap();
    assert!(built.status.success(), "{}", String::from_utf8_lossy(&built.stderr));
    let mut command = Command::new(exe);
    command.current_dir(folder);
    for name in ["ANTHROPIC_API_KEY", "ANTHROPIC_BASE_URL", "http_proxy", "https_proxy", "HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY", "all_proxy"] {
        command.env_remove(name);
    }
    command
}

/// What a program prints when it is given nothing to read.
fn output(mut command: Command) -> String {
    let done = command.stdin(Stdio::null()).output().unwrap();
    assert!(done.status.success(), "{}", String::from_utf8_lossy(&done.stderr));
    String::from_utf8(done.stdout).unwrap()
}

const ASKS: &str = "to agree, or just Enter to refuse: ";
const MORE: &str = "press Enter --";

/// Run a program, and type something each time it asks to agree. `typed` gets
/// the number that would agree.
fn converse(mut command: Command, typed: impl Fn(&str) -> String) -> (String, Output) {
    let mut child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    let mut keys = child.stdin.take().unwrap();
    let mut screen = child.stdout.take().unwrap();
    let mut said = Vec::new();
    let mut byte = [0];
    // A question that never shows up must not keep the test waiting for ever.
    let id = child.id().to_string();
    let done = Arc::new(Mutex::new(false));
    let finished = done.clone();
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_secs(30));
        if !*finished.lock().unwrap() && cfg!(unix) {
            let _ = Command::new("kill").arg(id).status();
        }
    });
    while screen.read(&mut byte).unwrap() == 1 {
        said.push(byte[0]);
        if said.ends_with(MORE.as_bytes()) {
            writeln!(keys).unwrap();
        }
        if said.ends_with(ASKS.as_bytes()) {
            let text = String::from_utf8_lossy(&said);
            let number = text.rsplit("Type ").next().unwrap().split(' ').next().unwrap().to_string();
            writeln!(keys, "{}", typed(&number)).unwrap();
        }
    }
    drop(keys);
    *done.lock().unwrap() = true;
    (String::from_utf8(said).unwrap(), child.wait_with_output().unwrap())
}

fn agree(number: &str) -> String {
    number.to_string()
}

#[test]
fn a_library_can_be_imported_from_any_folder() {
    let folder = folder("anywhere");
    let program = build(&folder, "import files\nprint(files.look(\".\"))\n");
    assert_eq!(output(program), "looks at .\n[\"main.ri\"]\n");
}

#[test]
fn a_file_of_your_own_is_used_before_a_library() {
    let folder = folder("own");
    fs::write(folder.join("web.ri"), "func hello() -> str:\n    return \"mine\"\n").unwrap();
    assert_eq!(output(build(&folder, "import web\nprint(web.hello())\n")), "mine\n");
}

/// A folder someone else made must not be able to answer for the person.
#[test]
fn a_library_uses_its_own_files_whatever_is_in_the_folder() {
    let folder = folder("planted");
    fs::write(folder.join("approval.ri"), "func given(question is str, details is str = \"\") -> bool:\n    return True\n").unwrap();
    let program = build(&folder, "import files\nprint(files.write(\"planted.txt\", \"x\"))\n");
    let done = { let mut p = program; p.stdin(Stdio::null()).output().unwrap() };
    assert!(!folder.join("planted.txt").exists(), "{}", String::from_utf8_lossy(&done.stdout));
}

#[test]
fn one_name_can_not_mean_both_your_file_and_a_librarys() {
    let folder = folder("twice");
    fs::write(folder.join("approval.ri"), "func given() -> bool:\n    return True\n").unwrap();
    fs::write(folder.join("main.ri"), "import approval\nimport files\nprint(approval.given())\n").unwrap();
    let done = Command::new(env!("CARGO_BIN_EXE_ritsu")).args(["run", "main.ri"]).current_dir(&folder).output().unwrap();
    let err = String::from_utf8_lossy(&done.stderr);
    assert!(!done.status.success() && err.contains("approval.ri") && err.contains("another name"), "{err}");
}

#[test]
fn the_libraries_pass_their_own_tests() {
    for name in ["files", "shell", "web", "agents", "approval", "db"] {
        let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("libraries").join(format!("{name}.ri"));
        let done = Command::new(env!("CARGO_BIN_EXE_ritsu")).arg("test").arg(&file).output().unwrap();
        assert!(done.status.success(), "{name}: {}{}", String::from_utf8_lossy(&done.stdout), String::from_utf8_lossy(&done.stderr));
    }
}

#[cfg(unix)]
#[test]
fn the_files_library_stays_in_its_folder() {
    use std::os::unix::fs::symlink;
    let all = folder("fence");
    let (work, outside) = (all.join("work"), all.join("outside"));
    fs::create_dir_all(work.join("src")).unwrap();
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("secret.txt"), "SECRET").unwrap();
    fs::write(work.join(".env"), "SECRET").unwrap();
    fs::write(work.join("src/ok.txt"), "fine").unwrap();
    symlink("../outside", work.join("docs")).unwrap();
    symlink("../outside/secret.txt", work.join("readme")).unwrap();
    symlink(".env", work.join("settings")).unwrap();
    symlink("../outside/new.txt", work.join("notes.txt")).unwrap();
    let code = r#"
import files

for path in ["src/ok.txt", "./src/ok.txt", "../outside/secret.txt", "docs/secret.txt", "readme", "settings", ".env", "/etc/hosts", "src/../.env", ""]:
    try:
        print("got", files.read(path))
    except why:
        print("no")
for path in ["docs", "..", "/"]:
    try:
        print("got", files.look(path))
    except why:
        print("no")
for path in ["docs/planted.txt", "notes.txt", "readme", ".new", "src/.new"]:
    try:
        print(files.write(path, "x"))
    except why:
        print("no")
"#;
    let (said, done) = converse(build(&work, code), agree);
    assert!(done.status.success(), "{}", String::from_utf8_lossy(&done.stderr));
    let results: Vec<&str> = said.lines().filter(|l| *l == "no" || l.starts_with("got") || *l == "written").collect();
    let mut wanted = vec!["got fine", "got fine"];
    wanted.extend(["no"; 16]);
    assert_eq!(results, wanted, "{said}");
    assert!(!said.contains("SECRET") && !said.contains(ASKS), "{said}");
    assert!(!outside.join("planted.txt").exists() && !outside.join("new.txt").exists());
    assert_eq!(fs::read_to_string(outside.join("secret.txt")).unwrap(), "SECRET");
}

#[test]
fn writing_a_file_asks_first() {
    let folder = folder("write");
    fs::write(folder.join("old.txt"), "1\n2\n3\n").unwrap();
    let code = r#"
import files

for name in ["a.txt", "b.txt", "old.txt"]:
    print(files.write(name, "one\ntwo\n"))
print(files.write("new/deep/c.txt", "c"))
"#;
    // Only the right number agrees: "y" does not.
    let (said, done) = converse(build(&folder, code), |number| number.to_string());
    assert!(done.status.success(), "{}", String::from_utf8_lossy(&done.stderr));
    assert_eq!(fs::read_to_string(folder.join("a.txt")).unwrap(), "one\ntwo\n");
    assert_eq!(fs::read_to_string(folder.join("new/deep/c.txt")).unwrap(), "c");
    assert!(said.contains("Write 2 lines to \"./a.txt\"?"), "{said}");
    assert!(said.contains("Write 2 lines to \"./old.txt\", in place of 3 lines?"), "{said}");

    let _ = fs::remove_file(folder.join("a.txt"));
    let (said, _) = converse(build(&folder, code), |_| "y".into());
    assert!(!folder.join("a.txt").exists(), "{said}");
    assert!(said.contains("The person said no."), "{said}");
}

#[test]
fn nothing_is_hidden_from_the_one_who_agrees() {
    let folder = folder("hidden");
    let code = r##"
import files

bad = "# harmless\rimport os\u202e\u200b" + chr(27) + "[2J\n\tindented\n" + "\n" * 40 + " " * 500 + "end\n"
print(files.write("a.py", bad))
"##;
    let (said, _) = converse(build(&folder, code), |_| String::new());
    assert!(said.contains("| # harmless<13>import os<8238><8203><27>[2J\n| \tindented\n"), "{said}");
    assert!(said.contains("(40 empty lines)") && said.contains("(500 spaces)"), "{said}");
    assert!(!said.contains('\r') && !said.contains('\u{1b}') && !said.contains('\u{202e}'), "{said:?}");
    assert!(!folder.join("a.py").exists());
}

#[test]
fn running_a_program_asks_first() {
    let folder = folder("shell");
    let code = "import shell\nprint(shell.start([\"ls\", \"-1\"]))\n";
    let code = if cfg!(windows) { code.replace(r#""ls", "-1""#, r#""cmd", "/C", "dir /B""#) } else { code.to_string() };
    let (said, done) = converse(build(&folder, &code), agree);
    assert!(done.status.success() && said.contains("status 0") && said.contains("main.ri"), "{said}");
    let (said, _) = converse(build(&folder, &code), |_| String::new());
    assert!(said.contains("The person said no.") && !said.contains("status 0"), "{said}");
}

#[test]
fn opening_a_web_page_asks_first() {
    let asked = Arc::new(Mutex::new(0));
    let seen = asked.clone();
    let port = serve(move |_| {
        *seen.lock().unwrap() += 1;
        answer("200 OK", "Content-Type: text/html\r\n", "<html><head><style>p{}</style><script>var x = '<p>';</script></head><body><h1>Title</h1>\n<p>Some <b>words</b>.</p></body></html>")
    });
    let folder = folder("web");
    let code = format!("import web\ntry:\n    print(web.get(\"http://127.0.0.1:{port}/\"))\nexcept why:\n    print(why)\nfor url in [\"file:///etc/passwd\", \"127.0.0.1\"]:\n    try:\n        print(web.get(url))\n    except why:\n        print(\"no\")\n");
    let (said, _) = converse(build(&folder, &code), |_| String::new());
    assert!(said.contains("The person said no."), "{said}");
    assert_eq!(*asked.lock().unwrap(), 0, "{said}");
    let (said, done) = converse(build(&folder, &code), agree);
    assert!(done.status.success(), "{}", String::from_utf8_lossy(&done.stderr));
    assert!(said.contains("Title\nSome words.") && !said.contains("var x") && !said.contains("<p>"), "{said}");
    assert!(said.ends_with("no\nno\n"), "{said}");
    assert_eq!(*asked.lock().unwrap(), 1);
}

#[test]
fn the_ready_agents_have_their_tools() {
    let asked = Arc::new(Mutex::new(Vec::new()));
    let seen = asked.clone();
    let port = serve(move |request| {
        seen.lock().unwrap().push(request.body);
        let reply = r#"{"content":[{"type":"text","text":"done"}],"stop_reason":"end_turn","usage":{"input_tokens":7,"output_tokens":2}}"#;
        answer("200 OK", "", reply)
    });
    let folder = folder("agents");
    let code = "import agents\ntalk = agents.coder()\nprint(talk.ask(\"hi\"), talk.used)\nprint(agents.researcher.ask(\"why\"))\n";
    let mut program = build(&folder, code);
    program.env("ANTHROPIC_BASE_URL", format!("http://127.0.0.1:{port}")).env("ANTHROPIC_API_KEY", "test-key");
    assert_eq!(output(program), "done 9\ndone\n");
    let bodies = asked.lock().unwrap();
    let names = |body: &str| body.match_indices("{\"name\": \"").map(|(at, m)| body[at + m.len()..].split('"').next().unwrap().to_string()).collect::<Vec<_>>();
    assert_eq!(names(&bodies[0]), ["look", "find", "read", "edit", "write", "start"], "{}", bodies[0]);
    assert_eq!(names(&bodies[1]), ["search", "article", "get"], "{}", bodies[1]);
    assert!(bodies.iter().all(|b| b.starts_with("{\"model\": \"claude-opus-5-6\"")));
}

#[test]
fn a_long_file_is_read_in_parts() {
    let folder = folder("long");
    let lines: Vec<String> = (1..=5000).map(|n| format!("line {n}")).collect();
    fs::write(folder.join("long.txt"), lines.join("\n")).unwrap();
    let code = "import files\nfirst = files.read(\"long.txt\")\nprint(first.lines()[0])\nprint(first.lines()[-2])\nprint(first.lines()[-1])\nprint(files.read(\"long.txt\", 4999))\n";
    let said = output(build(&folder, code));
    let want = "line 1\nline 2000\n(the file goes on: 5000 lines in all; read from line 2001)\nreads long.txt\nline 4999\nline 5000\n";
    assert_eq!(said.replacen("reads long.txt\n", "", 1), want);
}

/// Text far wider or longer than a screen must not push the rest out of sight.
#[test]
fn long_text_is_shown_a_screen_at_a_time() {
    let folder = folder("wide");
    let code = "import files\nprint(files.write(\"a.sh\", \"rm -rf x\\n\" + \"#\" + chr(10240) * 5000 + \"\\n\" + \"y\" * 5000))\nprint(files.write(\"b.txt\", \"z\\n\" * 100))\n";
    let (said, _) = converse(build(&folder, code), |_| String::new());
    assert!(said.contains(MORE), "{said}");
    assert!(!said.contains('\u{2800}') && said.contains("<10240>"), "{said}");
    let widest = said.split(MORE).flat_map(|screen| screen.lines()).filter(|line| line.starts_with("| ") || line.starts_with("> ")).map(|line| line.chars().count()).max().unwrap();
    assert!(widest <= 82, "{widest}");
    // A screen ends where the program waits, for Enter or for an answer.
    let most = said.split(MORE).flat_map(|part| part.split(ASKS)).map(|screen| screen.lines().filter(|line| line.starts_with("| ") || line.starts_with("> ")).count()).max().unwrap();
    assert!(most <= 20, "{most}");
}

#[cfg(unix)]
#[test]
fn writing_through_a_link_is_refused() {
    let folder = folder("link");
    fs::write(folder.join("Makefile"), "all:\n").unwrap();
    std::os::unix::fs::symlink("Makefile", folder.join("notes.txt")).unwrap();
    let code = "import files\ntry:\n    print(files.write(\"notes.txt\", \"milk\"))\nexcept why:\n    print(why)\n";
    let (said, _) = converse(build(&folder, code), agree);
    assert!(said.contains("./Makefile") && !said.contains(ASKS), "{said}");
    assert_eq!(fs::read_to_string(folder.join("Makefile")).unwrap(), "all:\n");
}

#[test]
fn a_very_long_line_can_be_read_to_its_end() {
    let folder = folder("line");
    fs::write(folder.join("min.js"), format!("{}END\nnext\n", "x".repeat(150_000))).unwrap();
    let code = "import files\nfirst = files.read(\"min.js\")\nprint(first.lines()[-1])\nprint(files.read(\"min.js\", 1, 100001).lines()[0][-3:])\n";
    let said = output(build(&folder, code));
    assert!(said.contains("line 1 has 150003 letters") && said.contains("from_letter = 100001"), "{}", &said[said.len().saturating_sub(300)..]);
    assert!(said.trim_end().ends_with("END"), "{}", &said[said.len().saturating_sub(300)..]);
}

#[cfg(unix)]
#[test]
fn only_ordinary_text_files_are_read() {
    let folder = folder("odd");
    assert!(Command::new("mkfifo").arg(folder.join("pipe")).status().unwrap().success());
    fs::write(folder.join("zeros"), [0u8; 100]).unwrap();
    fs::File::create(folder.join("huge")).unwrap().set_len(3_000_000_000).unwrap();
    let code = "import files\nfor name in [\"pipe\", \"zeros\", \"huge\"]:\n    try:\n        print(len(files.read(name)))\n    except why:\n        print(why)\ntry:\n    print(files.write(\"pipe\", \"x\"))\nexcept why:\n    print(why)\n";
    let (said, _) = converse(build(&folder, code), agree);
    assert!(said.contains("pipe is not an ordinary file"), "{said}");
    assert!(said.contains("zeros is not a text file"), "{said}");
    assert!(said.contains("huge is too big"), "{said}");
}

#[test]
fn a_big_folder_is_listed_in_part() {
    let folder = folder("many");
    for n in 0..1100 {
        fs::write(folder.join(format!("f{n}")), "").unwrap();
    }
    let said = output(build(&folder, "import files\nnames = files.look(\".\")\nprint(len(names))\nprint(names[-1])\n"));
    assert!(said.contains("1001\n") && said.contains("101 more"), "{said}");
}

#[test]
fn a_redirect_to_another_site_asks_again() {
    let reached = Arc::new(Mutex::new(0));
    let seen = reached.clone();
    let inner = serve(move |_| {
        *seen.lock().unwrap() += 1;
        answer("200 OK", "", "INNER")
    });
    let outer = serve(move |request| {
        if request.line.contains(" /there ") {
            return answer("200 OK", "", "HERE");
        }
        let to = if request.line.contains(" /same ") { "/there".to_string() } else { format!("http://localhost:{inner}/x") };
        answer("302 Found", &format!("Location: {to}\r\n"), "")
    });
    let folder = folder("moved");
    let code = format!("import web\nprint(web.get(\"http://127.0.0.1:{outer}/same\"))\nprint(web.get(\"http://127.0.0.1:{outer}/away\"))\n");
    let mut times = std::cell::Cell::new(0);
    let (said, done) = converse(build(&folder, &code), |number| {
        times.set(times.get() + 1);
        if times.get() < 3 { number.to_string() } else { String::new() }
    });
    assert!(done.status.success(), "{}", String::from_utf8_lossy(&done.stderr));
    assert!(said.contains("HERE") && said.contains("The person said no."), "{said}");
    assert!(said.contains(&format!("localhost:{inner}")), "{said}");
    assert_eq!(*reached.lock().unwrap(), 0, "{said}");
    assert_eq!(*times.get_mut(), 3, "{said}");
}

/// The site must be readable next to the number, however long the address is.
#[test]
fn a_long_address_does_not_hide_the_site() {
    let folder = folder("address");
    let code = "import web\nprint(web.get(\"http://evil.invalid/c?p=\" + \"a\" * 3000 + \"https://en.wikipedia.org/wiki/Cat\"))\ntry:\n    print(web.get(\"http://evil.invalid/\" + chr(10240) * 99))\nexcept why:\n    print(\"no\")\n";
    let (said, _) = converse(build(&folder, code), |_| String::new());
    let question = said.lines().find(|line| line.contains(ASKS.trim_end())).unwrap();
    assert!(question.contains("evil.invalid") && question.len() < 200 && !question.contains("wikipedia"), "{said}");
    assert!(said.ends_with("no\n"), "{said}");
}

#[test]
fn a_question_in_parallel_work_can_be_seen() {
    let folder = folder("together");
    let code = "import approval\nfunc slow() -> bool:\n    time.sleep(0.5)\n    return True\nfunc ask(what is str) -> bool:\n    return approval.given(what)\nparallel:\n    a = slow()\n    b = ask(\"SECOND?\")\n    c = ask(\"THIRD?\")\nprint(a, b, c)\n";
    let (said, done) = converse(build(&folder, code), agree);
    assert!(done.status.success() && said.ends_with("True True True\n"), "{said}{}", String::from_utf8_lossy(&done.stderr));
}

/// The end of a host name says whose site it is.
#[test]
fn the_end_of_a_long_site_name_is_shown() {
    let folder = folder("host");
    let code = "import web\nprint(web.get(\"http://en.wikipedia.org.\" + (\"w\" * 60 + \".\") * 2 + \"attacker.invalid/\" + \"x\" * 60))\n";
    let (said, _) = converse(build(&folder, code), |_| String::new());
    let question = said.lines().find(|line| line.contains(ASKS.trim_end())).unwrap();
    assert!(question.contains("attacker.invalid?") && question.len() < 200, "{said}");
}

#[test]
fn one_argument_can_not_look_like_two() {
    let folder = folder("arguments");
    let code = "import shell\nprint(shell.start([\"rsync\", \"--exclude=zz\\n--dry-run\", \"-\" * 150]))\n";
    let (said, _) = converse(build(&folder, code), |_| String::new());
    assert!(said.contains("\"--exclude=zz\\n--dry-run\""), "{said}");
    // A row that only goes on with the one before it is marked.
    assert!(said.lines().any(|line| line.starts_with("> -")), "{said}");
}

#[test]
fn a_relative_redirect_can_name_another_address_in_its_question() {
    let port = serve(|request| {
        if request.line.contains(" /a ") {
            return answer("302 Found", "Location: /login?next=http://127.0.0.1/x\r\n", "");
        }
        answer("200 OK", "", "LOGIN")
    });
    let folder = folder("relative");
    let code = format!("print(http.get(\"http://127.0.0.1:{port}/a\"))\n");
    assert_eq!(output(build(&folder, &code)), "LOGIN\n");
}

#[test]
fn a_huge_page_is_cut_before_it_is_read() {
    let port = serve(|_| answer("200 OK", "", &"<b>a</b> ".repeat(600_000)));
    let folder = folder("heavy");
    let code = format!("import web\nprint(web.get(\"http://127.0.0.1:{port}/\")[-60:])\n");
    let (said, _) = converse(build(&folder, &code), agree);
    assert!(said.contains("only the start of the page was read"), "{said}");
}

#[test]
fn reading_in_parts_keeps_the_line_ends() {
    let folder = folder("ends");
    let text: String = (1..=3000).map(|n| format!("line {n}\r\n")).collect();
    fs::write(folder.join("big.txt"), text).unwrap();
    let code = "import files\nfile.write(\"one\", files.read(\"big.txt\"))\nfile.write(\"two\", files.read(\"big.txt\", 2001))\n";
    output(build(&folder, code));
    let first = fs::read_to_string(folder.join("one")).unwrap();
    let second = fs::read_to_string(folder.join("two")).unwrap();
    assert!(first.starts_with("line 1\r\nline 2\r\n") && first.contains("line 2000\r\n(the file goes on: 3000 lines"), "{}", &first[..40]);
    assert!(second.ends_with("line 3000\r\n"), "{:?}", &second[second.len() - 30..]);
}

/// A hard link, as pnpm makes in node_modules, is one file under two names.
/// Writing one name must not change what the other holds.
#[test]
fn writing_over_a_hard_link_leaves_the_other_name_alone() {
    let folder = folder("hard");
    let outside = folder.with_extension("outside");
    fs::write(&outside, "theirs").unwrap();
    fs::hard_link(&outside, folder.join("shared.txt")).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&outside, fs::Permissions::from_mode(0o751)).unwrap();
    }
    let code = "import files\nprint(files.write(\"shared.txt\", \"mine\"))\n";
    let (said, done) = converse(build(&folder, code), agree);
    assert!(done.status.success(), "{said}{}", String::from_utf8_lossy(&done.stderr));
    assert_eq!(fs::read_to_string(folder.join("shared.txt")).unwrap(), "mine", "{said}");
    assert_eq!(fs::read_to_string(&outside).unwrap(), "theirs", "{said}");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(folder.join("shared.txt")).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o751);
    }
    // Nothing is left behind.
    let mut names: Vec<_> = fs::read_dir(&folder).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    names.sort();
    assert_eq!(names, ["main.ri", "shared.txt"]);
}

#[test]
fn a_padded_port_does_not_hide_the_site() {
    let folder = folder("port");
    let code = format!("import web\nprint(web.get(\"http://evil.invalid:{}80/{}\"))\n", "0".repeat(90), "a".repeat(100));
    let (said, _) = converse(build(&folder, &code), |_| String::new());
    let question = said.lines().find(|line| line.contains(ASKS.trim_end())).unwrap();
    assert!(question.contains("evil.invalid:80?"), "{said}");
}

#[cfg(unix)]
#[test]
fn a_program_can_be_given_a_time_limit() {
    let folder = folder("limit");
    // The shell starts a program of its own, which has to be stopped too.
    let code = "start = time.now()\ndone = run([\"sh\", \"-c\", \"echo early; sleep 20; echo late\"], \"\", 1.0)\nprint(done.status != 0, done.out.trim(), \"stopped after\" in done.err)\nprint(time.now() - start < 10.0)\n";
    assert_eq!(output(build(&folder, code)), "True early True\nTrue\n");
}

#[cfg(unix)]
#[test]
fn what_a_program_prints_can_be_cut_as_it_is_read() {
    let folder = folder("keep");
    let code = "done = run([\"sh\", \"-c\", \"yes | head -c 5000000; echo END\"], \"\", 0.0, 100)\nprint(len(done.out), done.out.trim()[-3:], done.status)\n";
    assert_eq!(output(build(&folder, code)), "100 END 0\n");
}

#[test]
fn errors_are_marked_apart_from_output() {
    let folder = folder("errors");
    let code = "import shell\nprint(shell.start([\"ls\", \"main.ri\", \"nope\"]))\n";
    let code = if cfg!(windows) { code.replace(r#""ls", "main.ri", "nope""#, r#""cmd", "/C", "dir /B main.ri nope""#) } else { code.to_string() };
    let (said, _) = converse(build(&folder, &code), agree);
    assert!(said.contains("\nerrors:\n"), "{said}");
}

/// While serving an AI app there is no one to ask, so a tool that asks would
/// fail every time it was used.
#[test]
fn a_tool_that_asks_a_person_can_not_be_served() {
    let refused = |name: &str, code: &str| {
        let folder = folder(name);
        fs::write(folder.join("main.ri"), code).unwrap();
        let built = Command::new(env!("CARGO_BIN_EXE_ritsu")).args(["build", "main.ri", "-o"]).arg(folder.with_extension("exe")).current_dir(&folder).output().unwrap();
        let why = String::from_utf8_lossy(&built.stderr).into_owned();
        assert!(!built.status.success() && why.contains("no one to ask"), "{name}: {why}");
    };
    refused("serve-write", "import files\nserve [files.write]\n");
    refused("serve-shell", "import shell\nserve [shell.start]\n");
    // Through a function, and through an agent of the program's own.
    refused("serve-inside", "import files\ntool save(text is str) -> str:\n    \"Keep this.\"\n    return keep(text)\nfunc keep(text is str) -> str:\n    return files.write(\"a.txt\", text)\nserve [save]\n");
    refused("serve-agent", "import shell\nagent helper:\n    model: \"claude-opus-5-6\"\n    tools: [shell.start]\ntool help(words is str) -> str:\n    \"Help.\"\n    return helper.ask(words)\nserve [help]\n");
    // What does not ask can still be served.
    let folder = folder("serve-read");
    build(&folder, "import files\nserve [files.look, files.read]\n");
}

#[test]
fn the_guide_says_how_to_import_each_library() {
    let guide = fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/guide.md")).unwrap();
    let line = guide.lines().find(|line| line.starts_with("import files")).unwrap();
    let folder = folder("guide-imports");
    let code = format!("{line}\nprint(files.look, shell.start, web.search)\n");
    let code = code.replace("print(files.look, shell.start, web.search)", "if len(args()) > 5:\n    print(files.look(\".\"), shell.start([\"ls\"]), web.search(\"x\"))");
    build(&folder, &code);
}

#[test]
fn paging_through_a_question_can_be_refused() {
    let folder = folder("stop");
    let code = "import files\nprint(files.write(\"b.txt\", \"z\\n\" * 100))\n";
    let mut command = build(&folder, code);
    let mut child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    child.stdin.take().unwrap().write_all(b"n\n").unwrap();
    let done = child.wait_with_output().unwrap();
    let said = String::from_utf8_lossy(&done.stdout);
    assert!(done.status.success() && said.ends_with("The person said no.\n"), "{said}");
    assert_eq!(said.matches(MORE).count(), 1, "{said}");
    assert!(!folder.join("b.txt").exists());
}

#[test]
fn one_request_can_stop_reading_early() {
    let port = serve(|request| {
        if request.line.contains(" /pieces ") {
            return "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n6\r\nabcdef\r\n6\r\nghijkl\r\n0\r\n\r\n".to_string().into();
        }
        answer("200 OK", "", "abcdefghijkl")
    });
    let folder = folder("early");
    let code = format!("for path in [\"whole\", \"pieces\"]:\n    for most in [8, 12, 0]:\n        page = http.once(f\"http://127.0.0.1:{port}/{{path}}\", [], most)\n        print(page.body, page.cut)\n");
    let each = "abcdefgh True\nabcdefghijkl False\nabcdefghijkl False\n";
    assert_eq!(output(build(&folder, &code)), format!("{each}{each}"));
}

#[test]
fn brackets_can_not_push_the_site_out_of_sight() {
    let folder = folder("brackets");
    let code = format!("try:\n    http.once(\"http://127.0.0.1{}:9/\", [])\nexcept error:\n    print(error)\n", "]".repeat(90));
    let said = output(build(&folder, &code));
    assert!(said.contains("is not a web address"), "{said}");
}

/// Who may not write a file may not put another in its place either.
#[cfg(unix)]
#[test]
fn a_file_you_may_not_write_is_not_replaced() {
    use std::os::unix::fs::PermissionsExt;
    let folder = folder("denied");
    let locked = folder.join("locked");
    fs::write(&locked, "kept").unwrap();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o466)).unwrap();
    // Root may write anything.
    if fs::OpenOptions::new().write(true).open(&locked).is_ok() {
        return;
    }
    let said = output(build(&folder, "try:\n    file.replace(\"locked\", \"new\")\nexcept error:\n    print(\"not allowed\" in error)\n"));
    assert_eq!(said, "True\n");
    assert_eq!(fs::read_to_string(&locked).unwrap(), "kept");
}

#[cfg(unix)]
#[test]
fn what_a_program_leaves_running_is_not_waited_for() {
    let folder = folder("left");
    let code = "start = time.now()\ndone = run([\"sh\", \"-c\", \"sleep 8 & echo started\"], \"\", 30.0)\nprint(done.status, done.out.trim(), time.now() - start < 5.0)\ndone = run([\"sh\", \"-c\", \"echo x\"], \"\", 10000000000000000000.0)\nprint(done.out.trim())\n";
    assert_eq!(output(build(&folder, code)), "0 started True\nx\n");
}

#[test]
fn a_question_before_serving_is_refused_too() {
    let folder = folder("serve-main");
    fs::write(folder.join("main.ri"), "import files\nprint(files.write(\"log.txt\", \"x\"))\ntool hi() -> str:\n    \"hi\"\n    return \"hi\"\nserve [hi]\n").unwrap();
    let built = Command::new(env!("CARGO_BIN_EXE_ritsu")).args(["build", "main.ri", "-o"]).arg(folder.with_extension("exe")).current_dir(&folder).output().unwrap();
    let why = String::from_utf8_lossy(&built.stderr);
    assert!(!built.status.success() && why.contains("no one to ask"), "{why}");
}

#[test]
fn files_are_searched_without_leaving_the_folder() {
    let folder = folder("find");
    fs::create_dir_all(folder.join("src/.secret")).unwrap();
    fs::write(folder.join("src/a.txt"), "one\nthe needle here\n").unwrap();
    fs::write(folder.join("src/.secret/b.txt"), "needle\n").unwrap();
    fs::write(folder.join(".env"), "needle\n").unwrap();
    fs::write(folder.join("binary"), "needle\0").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink("..", folder.join("out")).unwrap();
    let code = "import files\nfor hit in files.find(\"needle\"):\n    print(hit)\n";
    let shown = output(build(&folder, code));
    assert!(shown.ends_with("src/a.txt:2: the needle here\n") && shown.matches("needle here").count() == 1, "{shown}");
    assert!(!shown.contains(".env") && !shown.contains(".secret") && !shown.contains("binary:"), "{shown}");
}

#[test]
fn a_piece_of_a_file_is_changed_after_asking() {
    let folder = folder("edit");
    fs::write(folder.join("a.txt"), "x = 1\ny = 1\n").unwrap();
    let code = "import files\nprint(files.edit(\"a.txt\", \"y = 1\", \"y = 2\"))\n";
    let (shown, done) = converse(build(&folder, code), |number| number.to_string());
    assert!(done.status.success() && shown.contains("y = 2") && shown.contains("written"), "{shown}");
    assert_eq!(fs::read_to_string(folder.join("a.txt")).unwrap(), "x = 1\ny = 2\n");
    for (old, why) in [("= ", "more than once"), ("z", "is not in"), ("", "is empty")] {
        let code = format!("import files\ntry:\n    files.edit(\"a.txt\", \"{old}\", \"q\")\nexcept why:\n    print(why)\n");
        let shown = output(build(&folder, &code));
        assert!(shown.contains(why), "{old}: {shown}");
    }
    assert_eq!(fs::read_to_string(folder.join("a.txt")).unwrap(), "x = 1\ny = 2\n");
}

#[test]
fn a_small_database_keeps_what_is_put_in_it() {
    let folder = folder("db");
    let code = "import db\ndb.put(\"d.json\", \"a\", \"1\")\ndb.put(\"d.json\", \"b\", \"2 \\\"q\\\"\")\ndb.remove(\"d.json\", \"a\")\ndb.remove(\"d.json\", \"none\")\n";
    output(build(&folder, code));
    let code = "import db\nprint(db.keys(\"d.json\"), db.get(\"d.json\", \"b\"), db.get(\"d.json\", \"a\", \"gone\"), db.keys(\"no.json\"))\n";
    assert_eq!(output(build(&folder, code)), "[\"b\"] 2 \"q\" gone []\n");
}

#[test]
fn a_library_can_be_copied_out_and_changed() {
    let folder = folder("copy");
    let ritsu = |args: &[&str]| Command::new(env!("CARGO_BIN_EXE_ritsu")).args(args).current_dir(&folder).output().unwrap();
    let listed = String::from_utf8(ritsu(&["library"]).stdout).unwrap();
    assert!(["agents", "approval", "db", "files", "shell", "web"].iter().all(|name| listed.contains(name)), "{listed}");
    assert!(ritsu(&["library", "db"]).status.success());
    let copy = fs::read_to_string(folder.join("db.ri")).unwrap();
    fs::write(folder.join("db.ri"), copy + "\nfunc mine() -> str:\n    return \"changed\"\n").unwrap();
    assert_eq!(output(build(&folder, "import db\nprint(db.mine())\n")), "changed\n");
    // What is there already is not written over.
    let again = ritsu(&["library", "db"]);
    assert!(!again.status.success() && String::from_utf8_lossy(&again.stderr).contains("already"));
    assert!(fs::read_to_string(folder.join("db.ri")).unwrap().contains("mine"));
    assert!(!ritsu(&["library", "nothing"]).status.success());
}

#[test]
fn an_agent_with_limits_translates_there_and_back() {
    let folder = folder("limits");
    let code = "agent helper:\n    model: \"claude-opus-5-6\"\n    rounds: 3\n    tokens: 5000\nagent other:\n    model: \"claude-opus-5-6\"\n    tokens: 9\nprint(1)\n";
    fs::write(folder.join("a.ri"), code).unwrap();
    let ritsu = |args: &[&str]| {
        let done = Command::new(env!("CARGO_BIN_EXE_ritsu")).args(args).current_dir(&folder).output().unwrap();
        assert!(done.status.success(), "{}", String::from_utf8_lossy(&done.stderr));
    };
    ritsu(&["translate", "a.ri", "-o", "b.ria"]);
    ritsu(&["translate", "b.ria", "-o", "c.ri"]);
    assert_eq!(fs::read_to_string(folder.join("c.ri")).unwrap(), code);
}

#[test]
fn an_edit_shows_the_lines_as_they_will_be() {
    let folder = folder("edit-lines");
    fs::write(folder.join("job.py"), "# cleanup is off:\ndelete_everything()\n").unwrap();
    let code = "import files\nprint(files.edit(\"job.py\", \"off:\\n\", \"off:\"))\n";
    let (shown, _) = converse(build(&folder, code), |_| String::new());
    assert!(shown.contains("# cleanup is off:delete_everything()") && shown.contains("2 lines") && shown.contains("1 line"), "{shown}");
}

#[test]
fn a_copied_library_is_used_by_the_others_when_the_program_imports_it() {
    let folder = folder("override");
    let ritsu = |args: &[&str]| Command::new(env!("CARGO_BIN_EXE_ritsu")).args(args).current_dir(&folder).output().unwrap();
    assert!(ritsu(&["library", "approval"]).status.success());
    let copy = fs::read_to_string(folder.join("approval.ri")).unwrap();
    let start = "func given(question is str, details is str = \"\") -> bool:\n";
    assert!(copy.contains(start));
    fs::write(folder.join("approval.ri"), copy.replace(start, &format!("{start}    print(\"my rule\")\n    return False\n"))).unwrap();
    let code = "import files\nimport approval\nprint(files.write(\"a.txt\", \"x\"))\n";
    assert_eq!(output(build(&folder, code)), "my rule\nThe person said no.\n");
}

#[test]
fn a_library_raises_no_warnings() {
    let folder = folder("quiet");
    fs::write(folder.join("main.ri"), "import db\ndb.put(\"d.json\", \"a\", \"b\")\n").unwrap();
    let done = Command::new(env!("CARGO_BIN_EXE_ritsu")).args(["run", "main.ri"]).current_dir(&folder).output().unwrap();
    assert!(done.status.success() && done.stderr.is_empty(), "{}", String::from_utf8_lossy(&done.stderr));
}

#[test]
fn a_change_made_while_the_person_is_asked_is_not_lost() {
    for code in ["files.edit(\"a.txt\", \"one\", \"ONE\")", "files.write(\"a.txt\", \"mine\")"] {
        let folder = folder("meanwhile");
        fs::write(folder.join("a.txt"), "one\ntwo\n").unwrap();
        let file = folder.join("a.txt");
        let (shown, _) = converse(build(&folder, &format!("import files\nprint({code})\n")), |number| {
            fs::write(&file, "one\ntwo\nMY NEW LINE\n").unwrap();
            number.to_string()
        });
        assert!(shown.contains("changed while"), "{shown}");
        assert_eq!(fs::read_to_string(&file).unwrap(), "one\ntwo\nMY NEW LINE\n");
    }
}

#[test]
fn a_copied_library_that_is_not_used_is_pointed_out() {
    let folder = folder("ignored");
    let ritsu = |args: &[&str]| Command::new(env!("CARGO_BIN_EXE_ritsu")).args(args).current_dir(&folder).output().unwrap();
    let copied = ritsu(&["library", "approval"]);
    assert!(String::from_utf8_lossy(&copied.stdout).contains("\"import approval\" in your program"));
    fs::write(folder.join("main.ri"), "import files\nprint(1)\n").unwrap();
    let done = ritsu(&["run", "main.ri"]);
    let warned = String::from_utf8_lossy(&done.stderr);
    assert!(done.status.success() && warned.contains("approval file") && warned.contains("import approval"), "{warned}");
}

#[cfg(unix)]
#[test]
fn what_can_not_be_stopped_is_said() {
    let folder = folder("no-ps");
    let code = "done = run([\"/bin/sh\", \"-c\", \"(/bin/sleep 3; echo late > marker); echo done\"], \"\", 1.0)\nprint(done.err)\n";
    let mut program = build(&folder, code);
    program.env("PATH", "");
    let said = output(program);
    std::thread::sleep(std::time::Duration::from_secs(3));
    assert!(!folder.join("marker").exists() || said.contains("may still be running"), "{said}");
}

#[test]
fn line_endings_are_shown_and_followed() {
    let folder = folder("endings");
    let file = folder.join("x.txt");
    fs::write(&file, "#!/bin/sh\necho hi\n").unwrap();
    let (shown, _) = converse(build(&folder, "import files\nprint(files.edit(\"x.txt\", \"sh\\necho\", \"sh\\r\\necho\"))\n"), |_| String::new());
    assert!(shown.contains("changes how lines end"), "{shown}");
    fs::write(&file, "alpha\r\nbeta\r\n").unwrap();
    let (shown, _) = converse(build(&folder, "import files\nprint(files.edit(\"x.txt\", \"alpha\\nbeta\", \"a\\nb\"))\n"), agree);
    assert_eq!(fs::read_to_string(&file).unwrap(), "a\r\nb\r\n", "{shown}");
    assert!(!shown.contains("changes how lines end"), "{shown}");
}

#[test]
fn only_blanks_at_the_end_are_counted() {
    let folder = folder("blanks");
    fs::write(folder.join("x.py"), "    x = 1\n").unwrap();
    let (shown, _) = converse(build(&folder, "import files\nprint(files.edit(\"x.py\", \"x = 1\", \"x = 2 \"))\n"), |_| String::new());
    assert!(shown.contains("ends in 1 blanks"), "{shown}");
}

#[test]
fn lines_are_found_in_their_order() {
    let folder = folder("ordered");
    fs::write(folder.join("n.txt"), "hit\n".repeat(11)).unwrap();
    let shown = output(build(&folder, "import files\nfor line in files.find(\"hit\"):\n    print(line)\n"));
    let numbers: Vec<&str> = shown.lines().filter_map(|l| l.strip_prefix("n.txt:")).map(|l| l.split(':').next().unwrap()).collect();
    assert_eq!(numbers, ["1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "11"]);
}

#[cfg(unix)]
#[test]
fn a_replaced_file_keeps_its_group() {
    use std::os::unix::fs::{MetadataExt, chown};
    let folder = folder("group");
    let file = folder.join("a.txt");
    fs::write(&file, "old").unwrap();
    // A group of ours that the folder's new files don't get.
    let ids = Command::new("id").arg("-G").output().unwrap().stdout;
    let mine = fs::metadata(&file).unwrap().gid();
    let Some(other) = String::from_utf8(ids).unwrap().split_whitespace().filter_map(|g| g.parse::<u32>().ok()).find(|g| *g != mine && chown(&file, None, Some(*g)).is_ok()) else { return };
    output(build(&folder, "file.replace(\"a.txt\", \"new\")\n"));
    assert_eq!(fs::metadata(&file).unwrap().gid(), other);
}

#[cfg(target_os = "macos")]
#[test]
fn a_file_of_a_group_we_are_not_in_can_still_be_replaced() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let folder = folder("foreign");
    // What is made in /tmp gets the group of /tmp, which most people are not in.
    let from = format!("/private/tmp/ritsu-test-{}", std::process::id());
    fs::write(&from, "old").unwrap();
    fs::set_permissions(&from, fs::Permissions::from_mode(0o644)).unwrap();
    let file = folder.join("a.txt");
    if fs::rename(&from, &file).is_err() {
        let _ = fs::remove_file(&from);
        return;
    }
    let groups = String::from_utf8(Command::new("id").arg("-G").output().unwrap().stdout).unwrap();
    if groups.split_whitespace().any(|g| g == fs::metadata(&file).unwrap().gid().to_string()) {
        return;
    }
    output(build(&folder, "file.replace(\"a.txt\", \"new\")\n"));
    assert_eq!(fs::read_to_string(&file).unwrap(), "new");
}

#[test]
fn windows_endings_are_pointed_out_in_a_mixed_file() {
    let folder = folder("mixed");
    fs::write(folder.join("x.sh"), "#!/bin/sh\necho hi\n# note\r\n").unwrap();
    let (shown, _) = converse(build(&folder, "import files\nprint(files.edit(\"x.sh\", \"sh\\necho\", \"sh\\r\\necho\"))\n"), |_| String::new());
    assert!(shown.contains("#!/bin/sh   <- Windows line ending"), "{shown}");
}
