use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn cases(dir: &str) -> Vec<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join(dir);
    let mut found: Vec<PathBuf> = fs::read_dir(&root)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "rit"))
        .collect();
    found.sort();
    assert!(!found.is_empty(), "no cases in {dir}");
    found
}

struct Ran {
    warned: String,
    built: bool,
    status: i32,
    out: String,
    err: String,
}

/// Build the program with the real compiler, then run the executable it made.
fn build_and_run(source: &Path) -> Ran {
    let exe = Path::new(env!("CARGO_TARGET_TMPDIR")).join(source.file_stem().unwrap());
    let _ = fs::remove_file(&exe);
    let build = Command::new(env!("CARGO_BIN_EXE_ritsu"))
        .args(["build".as_ref(), source.as_os_str(), "-o".as_ref(), exe.as_os_str()])
        .output()
        .unwrap();
    let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    if !build.status.success() {
        return Ran { warned: String::new(), built: false, status: build.status.code().unwrap_or(-1), out: text(&build.stdout), err: text(&build.stderr) };
    }
    // Count every piece of memory, and spoil it when freed so that using it
    // afterwards shows up as wrong output.
    let run = Command::new(&exe).env("RITSU_MEMORY", "1").env("MallocScribble", "1").output().unwrap();
    Ran { warned: text(&build.stderr), built: true, status: run.status.code().unwrap_or(-1), out: text(&run.stdout), err: text(&run.stderr) }
}

/// Run every case, a few at a time, and collect what went wrong.
fn check_all(dir: &str, check: impl Fn(&Path) -> Option<String> + Sync) {
    let cases = cases(dir);
    let next = std::sync::atomic::AtomicUsize::new(0);
    let failures = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                while let Some(case) = cases.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
                    failures.lock().unwrap().extend(check(case));
                }
            });
        }
    });
    report(failures.into_inner().unwrap());
}

fn report(failures: Vec<String>) {
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
}

#[test]
fn programs_print_the_expected_output() {
    check_all("programs", |source| {
        let want = fs::read_to_string(source.with_extension("out")).unwrap();
        let ran = build_and_run(source);
        let balanced = ran.err.trim().strip_prefix("memory: ").is_some_and(|m| {
            let counts: Vec<&str> = m.split(' ').collect();
            counts.len() == 4 && counts[0] == counts[2]
        });
        if !ran.built || ran.status != 0 || ran.out != want || !balanced || !ran.warned.is_empty() {
            return Some(format!("{}: status {}\n{}--- got\n{}{}--- want\n{want}", source.display(), ran.status, ran.warned, ran.out, ran.err));
        }
        None
    });
}

fn check_errors(dir: &str, should_build: bool) {
    check_all(dir, |source| {
        let want = fs::read_to_string(source.with_extension("err")).unwrap();
        let ran = build_and_run(source);
        let first = ran.err.lines().next().unwrap_or("");
        if ran.built != should_build || ran.status != 1 || first != want.trim_end() {
            return Some(format!("{}: built {}, status {}\n  got:  {first}\n  want: {}", source.display(), ran.built, ran.status, want.trim_end()));
        }
        None
    });
}

#[test]
fn mistakes_are_reported_before_the_program_is_built() {
    check_errors("compile_errors", false);
}

#[test]
fn failures_while_running_stop_with_a_message() {
    check_errors("runtime_errors", true);
}

/// Check everything that is printed about a program, for people and for agents.
fn check_words(dir: &str, should_build: bool) {
    check_all(dir, |source| {
        let mut wrong = String::new();
        for (flags, kind) in [(&[][..], "full"), (&["--agent"][..], "agent")] {
            let want = fs::read_to_string(source.with_extension(kind)).unwrap();
            let exe = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("{}-{kind}", source.file_stem().unwrap().display()));
            let done = Command::new(env!("CARGO_BIN_EXE_ritsu"))
                .arg("build")
                .args(flags)
                .args([source.as_os_str(), "-o".as_ref(), exe.as_os_str()])
                .output()
                .unwrap();
            let got = String::from_utf8_lossy(&done.stderr).into_owned();
            if done.status.success() != should_build || got != want {
                wrong += &format!("{} ({kind})\n--- got\n{got}--- want\n{want}\n", source.display());
            }
        }
        (!wrong.is_empty()).then_some(wrong)
    });
}

#[test]
fn mistakes_are_explained_in_full_and_in_short() {
    check_words("messages", false);
}

#[test]
fn lost_work_is_warned_about() {
    check_words("warnings", true);
}

/// Short programs with what they print, many in one file. Each ends with its
/// exit status, its output, and the first line of what it says went wrong.
/// Run with RITSU_ACCEPT=1 to write down what they do now, then read that.
#[test]
fn snippets_do_what_is_written_below_them() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/snippets");
    let mut files: Vec<PathBuf> = fs::read_dir(folder).unwrap().map(|e| e.unwrap().path()).collect();
    files.retain(|file| cfg!(unix) || !file.ends_with("unix.txt"));
    let mut wrong = Vec::new();
    for file in files {
        let name = file.file_stem().unwrap().to_string_lossy().into_owned();
        let accept = std::env::var("RITSU_ACCEPT").ok();
        if accept.as_ref().is_some_and(|only| only != "1" && *only != name) {
            continue;
        }
        let text = fs::read_to_string(&file).unwrap().replace("\r\n", "\n");
        let snippets: Vec<(&str, &str)> = text.trim_end().split("\n---\n").map(|s| s.split_once("\n=> ").unwrap_or((s, ""))).collect();
        let made: Vec<std::sync::Mutex<String>> = snippets.iter().map(|_| Default::default()).collect();
        let next = std::sync::atomic::AtomicUsize::new(0);
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    while let Some(i) = Some(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)).filter(|i| *i < snippets.len()) {
                        *made[i].lock().unwrap() = run_snippet(snippets[i].0, &format!("{name}-{i}"));
                    }
                });
            }
        });
        let made: Vec<String> = made.into_iter().map(|m| m.into_inner().unwrap()).collect();
        if accept.is_some() {
            let all: Vec<String> = snippets.iter().zip(&made).map(|((code, _), made)| format!("{code}\n=> {made}")).collect();
            fs::write(&file, all.join("\n---\n") + "\n").unwrap();
            continue;
        }
        for ((code, want), made) in snippets.iter().zip(&made) {
            if want != made {
                wrong.push(format!("{name}:\n{code}\n--- got\n{made}\n--- want\n{want}\n"));
            }
        }
    }
    report(wrong);
}

fn run_snippet(code: &str, name: &str) -> String {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join("snippets").join(name);
    let _ = fs::remove_dir_all(&folder);
    fs::create_dir_all(&folder).unwrap();
    let (args, code) = match code.strip_prefix("$ ") {
        Some(rest) => rest.split_once('\n').unwrap(),
        None => ("run main.rit", code),
    };
    for (i, file) in code.split("\n--- ").enumerate() {
        let (name, code) = if i == 0 { ("main.rit", file) } else { file.split_once('\n').unwrap() };
        fs::write(folder.join(name), format!("{code}\n")).unwrap();
    }
    let mut command = Command::new(env!("CARGO_BIN_EXE_ritsu"));
    command.args(args.split(' ')).current_dir(&folder).env("RITSU_MEMORY", "1").env("MallocScribble", "1");
    let ran = command.stdin(std::process::Stdio::null()).output().unwrap();
    let status = ran.status.code().unwrap_or(-1);
    let (out, err) = (String::from_utf8_lossy(&ran.stdout).replace("\r\n", "\n"), String::from_utf8_lossy(&ran.stderr).into_owned());
    let mut made = format!("{status}\n{out}");
    for line in err.lines() {
        let counts: Vec<&str> = line.split(' ').collect();
        // Everything has to be freed, unless the program was stopped.
        if counts[0] == "memory:" && counts[1] == counts[3] {
            continue;
        }
        made += &format!("!! {line}\n");
        break;
    }
    made.trim_end().to_string()
}
