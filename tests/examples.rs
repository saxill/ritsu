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
