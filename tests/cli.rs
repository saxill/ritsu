use std::fs;
use std::path::Path;
use std::process::Command;

/// Building must never write the program over the source it was built from.
#[test]
fn building_does_not_overwrite_the_source() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("overwrite");
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    for args in [vec!["build", "noext"], vec!["build", "a.ri", "-o", "./a.ri"]] {
        let source = dir.join(args[1]);
        fs::write(&source, "print(1)\n").unwrap();
        let done = Command::new(env!("CARGO_BIN_EXE_ritsu")).args(&args).current_dir(&dir).output().unwrap();
        assert!(!done.status.success(), "{args:?} was accepted");
        assert_eq!(fs::read(&source).unwrap(), b"print(1)\n", "{args:?} changed the source");
    }
}

/// Copies are the hidden cost of the memory design, so they can be listed.
#[test]
fn copies_are_listed_by_line() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("copies");
    fs::create_dir_all(&dir).unwrap();
    let source = dir.join("c.ri");
    fs::write(&source, "a = [1, 2]\nb = a\nb.add(3)\nprint(a)\nc = b\nprint(c)\n").unwrap();
    let done = Command::new(env!("CARGO_BIN_EXE_ritsu")).args(["build", "--copies", "c.ri"]).current_dir(&dir).output().unwrap();
    assert!(done.status.success());
    assert_eq!(String::from_utf8_lossy(&done.stdout), "line 2: copies a list[int]\n");
}

/// A downloaded copy keeps its linker beside it, and people reach it through a
/// shortcut. That linker has to be the one used, and it must not be told to
/// look for libraries in folders of the computer that made the download.
#[cfg(unix)]
#[test]
fn the_linker_beside_ritsu_is_used() {
    use std::os::unix::fs::{symlink, PermissionsExt};
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("beside");
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("download")).unwrap();
    fs::create_dir_all(dir.join("shortcuts")).unwrap();
    fs::copy(env!("CARGO_BIN_EXE_ritsu"), dir.join("download/ritsu")).unwrap();
    symlink(dir.join("download/ritsu"), dir.join("shortcuts/ritsu")).unwrap();
    // A stand-in linker that notes what it was told, then gives up.
    let linker = dir.join("download/rust-lld");
    fs::write(&linker, "#!/bin/sh\necho \"libraries=$LD_LIBRARY_PATH\" > \"$0.called\"\nexit 1\n").unwrap();
    fs::set_permissions(&linker, fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(dir.join("a.ri"), "print(1)\n").unwrap();
    Command::new(dir.join("shortcuts/ritsu"))
        .args(["build", "a.ri", "--for", "linux", "-o", "a-linux"])
        .current_dir(&dir)
        .env_remove("LD_LIBRARY_PATH")
        .output()
        .unwrap();
    let called = fs::read_to_string(dir.join("download/rust-lld.called")).expect("the linker beside ritsu was not used");
    assert_eq!(called, "libraries=\n");
}

/// The same source gives the same file, whenever it is built.
#[test]
fn a_program_built_later_is_the_same_file() {
    for target in ["windows", "linux"] {
        let name = format!("again-{target}");
        let first = build_for(target, &name);
        std::thread::sleep(std::time::Duration::from_millis(1100));
        assert!(build_for(target, &name) == first, "the {target} program changed with the time of day");
    }
}

fn build_for(target: &str, out: &str) -> Vec<u8> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let out = Path::new(env!("CARGO_TARGET_TMPDIR")).join(out);
    let _ = fs::remove_file(&out);
    let done = Command::new(env!("CARGO_BIN_EXE_ritsu"))
        .arg("build")
        .arg(root.join("tests/programs/groups.ri"))
        .args(["--for", target, "-o"])
        .arg(&out)
        .output()
        .unwrap();
    assert!(done.status.success(), "{}", String::from_utf8_lossy(&done.stderr));
    fs::read(&out).unwrap()
}

fn number(bytes: &[u8], at: usize, size: usize) -> u64 {
    bytes[at..at + size].iter().rev().fold(0, |n, b| n << 8 | u64::from(*b))
}

/// A Linux program must not need anything installed: no loader (PT_INTERP, 3)
/// and no shared libraries (PT_DYNAMIC, 2).
#[test]
fn linux_programs_stand_alone() {
    let elf = build_for("linux", "groups-linux");
    assert_eq!(&elf[..5], b"\x7fELF\x02");
    assert_eq!(number(&elf, 18, 2), 62, "not x86-64");
    let (table, size, count) = (number(&elf, 32, 8) as usize, number(&elf, 54, 2) as usize, number(&elf, 56, 2) as usize);
    let kinds: Vec<u64> = (0..count).map(|i| number(&elf, table + i * size, 4)).collect();
    assert!(!kinds.contains(&3) && !kinds.contains(&2), "needs shared libraries: {kinds:?}");
}

/// A Windows program may only need libraries that every Windows has.
#[test]
fn windows_programs_use_only_what_windows_has() {
    let exe = build_for("windows", "groups.exe");
    assert_eq!(&exe[..2], b"MZ");
    let pe = number(&exe, 0x3c, 4) as usize;
    assert_eq!(&exe[pe..pe + 4], b"PE\0\0");
    assert_eq!(number(&exe, pe + 4, 2), 0x8664, "not x86-64");
    // Windows copies the variables that each thread has its own copy of from
    // the area this table names. It must be all of the ".tls" section, and
    // there must be only one, or programs crash (and only with some versions of Rust).
    let sections = pe + 24 + number(&exe, pe + 20, 2) as usize;
    let all: Vec<_> = (0..number(&exe, pe + 6, 2) as usize)
        .map(|i| sections + 40 * i)
        .map(|s| (exe[s..s + 8].to_vec(), number(&exe, s + 8, 4), number(&exe, s + 12, 4), number(&exe, s + 20, 4)))
        .collect();
    let tls: Vec<_> = all.iter().filter(|(name, ..)| name.starts_with(b".tls")).collect();
    assert_eq!(tls.len(), 1, "the linker split the variables of each thread");
    let table = number(&exe, pe + 24 + 112 + 72, 4);
    let (_, _, start, place) = all.iter().find(|(_, size, start, _)| (*start..start + size).contains(&table)).unwrap();
    let table = (place + table - start) as usize;
    let base = number(&exe, pe + 24 + 24, 8);
    assert_eq!(number(&exe, table, 8) - base, tls[0].2, "the area starts in the wrong place");
    assert!(number(&exe, table + 8, 8) - base + 1 >= tls[0].2 + tls[0].1, "the area ends too early");

    let text = String::from_utf8_lossy(&exe).to_lowercase();
    let mut needs: Vec<&str> = text.split('\0').filter(|t| t.ends_with(".dll") && t.len() < 40).collect();
    needs.sort_unstable();
    needs.dedup();
    let known = ["kernel32.dll", "msvcrt.dll", "ntdll.dll", "api-ms-win-core-synch-l1-2-0.dll", "ws2_32.dll", "userenv.dll", "bcrypt.dll", "bcryptprimitives.dll", "advapi32.dll"];
    assert!(needs.contains(&"kernel32.dll") && needs.iter().all(|n| known.contains(n)), "{needs:?}");
}

#[test]
fn an_unknown_computer_is_refused() {
    let done = Command::new(env!("CARGO_BIN_EXE_ritsu")).args(["build", "a.ri", "--for", "toaster"]).output().unwrap();
    assert!(!done.status.success());
    let message = String::from_utf8_lossy(&done.stderr).into_owned();
    assert!(message.starts_with("ritsu can't build for \"toaster\"; choose mac, mac-arm, linux, linux-arm or windows"), "{message}");
}

/// Things people and AI models write out of habit from other languages, and
/// what the first line of the answer has to say.
const HABITS: &[(&str, &str)] = &[
    ("if True && False:\n    print(1)\n", "write \"and\" instead of \"&&\""),
    ("if True || False:\n    print(1)\n", "write \"or\" instead of \"||\""),
    ("print(!True)\n", "write \"not\" instead of \"!\""),
    ("x = true\n", "write \"True\" instead of \"true\""),
    ("x = None\n", "there is no \"None\" in Ritsu"),
    ("x = 1;\n", "start a new line instead of using \";\""),
    ("from os import path\n", "there is no \"os\" to import; file, env, args, run and exit are built in"),
    ("x = [1]\ndel x[0]\n", "use pop to take something out, like x.pop(1)"),
    ("raise ValueError\n", "use fail(\"what went wrong\") instead of \"raise\""),
    ("with open(\"a\") as f:\n    print(f)\n", "there is no \"with\"; file.read and file.write open and close files themselves"),
    ("let x = 1\n", "leave out \"let\"; write x = ..."),
    ("x = 1\nx++\n", "write \"x += 1\" instead of \"x++\""),
    ("x = 1\nif x = 1:\n    print(x)\n", "use \"==\" to compare"),
    ("x = 1\nif x == 1:\n    print(1)\nelse if x == 2:\n    print(2)\n", "write \"elif\" instead of \"else if\""),
    ("x = 1\nif x == 1:\n    print(1)\nelseif x == 2:\n    print(2)\n", "write \"elif\" instead of \"elseif\""),
    ("print \"a\"\n", "put brackets around it, like print(\"a\")"),
    ("xs = [1]\nprint(xs.length)\n", "use len(...) to count"),
    ("xs = [1]\nprint(xs.len())\n", "use len(...) to count"),
    ("xs = [2, 1]\nxs.sort()\n", "write \"xs = sort(xs)\""),
    ("xs = [1]\nprint(xs.contains(1))\n", "write \"x in items\""),
    ("try:\n    x = 1\n", "a \"try\" needs an \"except why:\" below it, saying what to do then"),
    ("x = lambda y: y\n", "there is no \"lambda\"; write a func"),
    ("print(5.upper())\n", "an int has no \"upper\""),
    ("name = \"a\"\nprint(name.uper())\n", "a str has no \"uper\". Did you mean \"upper\"?"),
    ("func area(w is int):\n    return w\nprint(aera(1))\n", "there is no function called \"aera\". Did you mean \"area\"?"),
    ("func f(c is strr):\n    return c\n", "there is no type called \"strr\". Did you mean \"str\"?"),
    ("x = \"a\nprint(x)\n", "this text is missing its closing quote"),
    ("func f(x is int) -> int\n    return x\n", "this line needs \":\" at the end"),
    ("x = \"\"\"a\n", "this text is missing its closing \"\"\""),
    ("serve weather\n", "write the tools in square brackets, like: serve [weather]"),
];

#[test]
fn habits_from_other_languages_get_a_useful_answer() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("habits");
    fs::create_dir_all(&dir).unwrap();
    let mut wrong = String::new();
    for (i, (code, want)) in HABITS.iter().enumerate() {
        let source = dir.join(format!("h{i}.ri"));
        fs::write(&source, code).unwrap();
        let done = Command::new(env!("CARGO_BIN_EXE_ritsu")).arg("build").arg(&source).current_dir(&dir).output().unwrap();
        let said = String::from_utf8_lossy(&done.stderr).into_owned();
        let first = said.lines().next().unwrap_or("");
        if done.status.success() || !first.ends_with(want) {
            wrong += &format!("{code}  got:  {first}\n  want: {want}\n");
        }
    }
    assert!(wrong.is_empty(), "\n{wrong}");
}

/// "ritsu run" has the source at hand, so it shows the line that failed.
#[test]
fn run_shows_the_line_that_failed() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("run-line");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("z.ri"), "x = 0\nif x == 0:\n    print(5 // x)\n").unwrap();
    for (flags, want) in [(&[][..], "line 3: division by zero\n      print(5 // x)\n"), (&["--agent"][..], "3 division by zero\n")] {
        let done = Command::new(env!("CARGO_BIN_EXE_ritsu")).arg("run").args(flags).arg("z.ri").current_dir(&dir).output().unwrap();
        assert_eq!(done.status.code(), Some(1));
        assert_eq!(String::from_utf8_lossy(&done.stderr), want);
    }
}

#[test]
fn a_program_gets_what_was_typed_after_it_and_while_it_runs() {
    use std::io::Write;
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("typed");
    fs::create_dir_all(&dir).unwrap();
    let code = "print(args())\nname = input(\"name? \")\nage = input() -> int\nprint(f\"{name} is {age}\")\ninput(\"more? \")\n";
    fs::write(dir.join("t.ri"), code).unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_ritsu"));
    command.args(["run", "t.ri", "--agent", "one", "--two", "t h r é e"]).current_dir(&dir);
    use std::process::Stdio;
    let mut child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    child.stdin.take().unwrap().write_all("Ada Lovelace\r\n36\n".as_bytes()).unwrap();
    let done = child.wait_with_output().unwrap();
    let want = "[\"one\", \"--two\", \"t h r é e\"]\nname? Ada Lovelace is 36\nmore? ";
    assert_eq!(String::from_utf8_lossy(&done.stdout).replace("\r\n", "\n"), want);
    assert_eq!(String::from_utf8_lossy(&done.stderr), "5 there is no more input\n");
}

#[test]
fn tests_in_a_program_are_run_by_ritsu_test() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("tests");
    fs::create_dir_all(&dir).unwrap();
    let code = "func add(a is int, b is int) -> int:\n    return a + b\n\nprint(\"only when it runs\")\n\ntest \"adding\":\n    assert add(1, 2) == 3\n\ntest \"words\":\n    print(\"inside\")\n    word = \"a\" + (add(1, 1) -> str)\n    assert word == \"a3\"\n";
    fs::write(dir.join("t.ri"), code).unwrap();
    fs::write(dir.join("none.ri"), "print(1)\n").unwrap();
    // A test may be called what a function is called.
    fs::write(dir.join("same.ri"), "func add(a is int) -> int:\n    return a + 1\n\ntest \"add\":\n    assert add(1) == 2\n").unwrap();
    let ritsu = |args: &[&str]| {
        let done = Command::new(env!("CARGO_BIN_EXE_ritsu")).args(args).current_dir(&dir).output().unwrap();
        let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).replace("\r\n", "\n");
        (done.status.code().unwrap(), text(&done.stdout), text(&done.stderr))
    };
    let full = "ok      adding\ninside\nfailed  words\n        line 12: assert failed: \"a2\" == \"a3\"\n          assert word == \"a3\"\n\n1 passed, 1 failed\n";
    assert_eq!(ritsu(&["test", "t.ri"]), (1, full.into(), String::new()));
    let short = "inside\nfailed words: 12 assert failed: \"a2\" == \"a3\"\n1 passed, 1 failed\n";
    assert_eq!(ritsu(&["test", "t.ri", "--agent"]), (1, short.into(), String::new()));
    assert_eq!(ritsu(&["run", "t.ri"]), (0, "only when it runs\n".into(), String::new()));
    assert_eq!(ritsu(&["test", "same.ri"]), (0, "ok      add\n\n1 passed\n".into(), String::new()));
    let (status, out, err) = ritsu(&["test", "none.ri"]);
    assert_eq!((status, out.as_str()), (1, ""));
    assert!(err.starts_with("none.ri has no tests yet."), "{err}");
}

/// Programs that people don't write, but other programs might.
#[test]
fn deep_code_and_odd_files_are_fine() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("odd");
    fs::create_dir_all(&dir).unwrap();
    let deep = |open: &str, inside: &str, close: &str, n: usize| format!("x = [0]\nprint({}{inside}{})\n", open.repeat(n), close.repeat(n));
    let steps: String = (0..1000).map(|i| format!("elif x == [{i}, 1]: print({i})\n")).collect();
    let programs = [
        // Took twice as long to build for each level, once.
        ("positions", deep("x[", "0", "]", 100), "0\n"),
        ("brackets", deep("(", "1", ")", 5000), "1\n"),
        ("minus", deep("- ", "1", "", 2000), "1\n"),
        ("sum", deep("1 + ", "1", "", 2000), "2001\n"),
        ("steps", format!("x = [0]\nif x == [1]: print(1)\n{steps}else: print(\"none\")\n"), "none\n"),
        ("mark", "\u{feff}print(\"hi\")\r\n".to_string(), "hi\n"),
        ("empty", String::new(), ""),
    ];
    for (name, code, want) in programs {
        let source = dir.join(format!("{name}.ri"));
        fs::write(&source, code).unwrap();
        let done = Command::new(env!("CARGO_BIN_EXE_ritsu")).arg("run").arg(&source).output().unwrap();
        assert!(done.status.success(), "{name}: {}", String::from_utf8_lossy(&done.stderr));
        assert_eq!(String::from_utf8_lossy(&done.stdout), want, "{name}");
    }
    fs::write(dir.join("not_text.ri"), [b'a', 0xff, b'\n']).unwrap();
    let done = Command::new(env!("CARGO_BIN_EXE_ritsu")).arg("run").arg(dir.join("not_text.ri")).output().unwrap();
    assert!(!done.status.success() && String::from_utf8_lossy(&done.stderr).contains("not saved as UTF-8"));
}
