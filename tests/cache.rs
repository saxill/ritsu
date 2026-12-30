//! Building again makes machine code only for what changed, and building on
//! many threads gives the same program as building on one.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// A folder of its own for one test.
fn folder(name: &str) -> PathBuf {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("cache-{name}"));
    let _ = fs::remove_dir_all(&folder);
    fs::create_dir_all(&folder).unwrap();
    folder
}

fn output(command: &mut Command) -> (bool, String, String) {
    let done = command.output().unwrap();
    let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    (done.status.success(), text(&done.stdout), text(&done.stderr))
}

struct Built {
    made: usize,
    reused: usize,
    /// What the program says when run, errors included.
    says: String,
}

/// Build `code` as a.ri, keeping machine code in `cache`, then run it.
fn build_with(folder: &Path, code: &str, cache: &str) -> Built {
    fs::write(folder.join("a.ri"), code).unwrap();
    let mut ritsu = Command::new(env!("CARGO_BIN_EXE_ritsu"));
    ritsu.args(["build", "a.ri", "-o", "out"]).current_dir(folder);
    ritsu.env("RITSU_CACHE", cache).env("RITSU_BUILD_REPORT", "1");
    let (ok, _, err) = output(&mut ritsu);
    assert!(ok, "{code}\n{err}");
    let report = err.lines().find_map(|l| l.strip_prefix("machine code: ")).unwrap_or_else(|| panic!("no report in:\n{err}"));
    let mut numbers = report.split(|c: char| !c.is_ascii_digit()).filter_map(|n| n.parse().ok());
    let (made, reused) = (numbers.next().unwrap(), numbers.next().unwrap());
    let (_, out, err) = output(&mut Command::new(folder.join("out")));
    Built { made, reused, says: out + &err }
}

fn build(folder: &Path, code: &str) -> Built {
    build_with(folder, code, folder.join("kept").to_str().unwrap())
}

/// Two functions that call themselves, so neither is pasted into the lines below.
const TWO: &str = "\
func first(n is int) -> int:
    if n <= 0:
        return 1
    return n + first(n - 1)

func second(n is int) -> int:
    if n <= 0:
        return 2
    return n * 2 + second(n - 1)

print(first(3) + second(3))
";

#[test]
fn nothing_changed_so_nothing_is_made() {
    let folder = folder("same");
    let first = build(&folder, TWO);
    assert_eq!((first.made, first.reused, first.says.as_str()), (3, 0, "21\n"));
    let again = build(&folder, TWO);
    assert_eq!((again.made, again.reused, again.says.as_str()), (0, 3, "21\n"));
}

#[test]
fn only_the_edited_function_is_made_again() {
    let folder = folder("edit");
    build(&folder, TWO);
    let after = build(&folder, &TWO.replace("return 2\n", "return 5\n"));
    assert_eq!((after.made, after.reused, after.says.as_str()), (1, 2, "24\n"));
}

#[test]
fn a_function_added_above_does_not_remake_the_rest() {
    let folder = folder("added");
    build(&folder, TWO);
    let code = format!("func third(n is int) -> int:\n    return third(n) + 1\n\n{TWO}");
    let after = build(&folder, &code);
    assert_eq!((after.made, after.reused, after.says.as_str()), (1, 3, "21\n"));
}

#[test]
fn reused_code_still_names_the_line_it_stopped_at() {
    let folder = folder("lines");
    let code = "\
func split(n is int, by is int) -> int:
    if n <= 0:
        return split(1, by)
    return n // by

print(split(4, 0))
";
    let first = build(&folder, code);
    assert!(first.says.contains("line 4"), "{}", first.says);
    let moved = build(&folder, &format!("\n\n\n{code}"));
    assert!(moved.says.contains("line 7"), "{}", moved.says);
    assert_eq!(moved.made, 0, "only the lines moved");
}

#[test]
fn a_change_to_a_pasted_function_reaches_its_callers() {
    let folder = folder("pasted");
    let code = "\
func double(n is int) -> int:
    return n * 2

func total(n is int) -> int:
    if n <= 0:
        return 0
    return double(n) + total(n - 1)

print(total(3))
";
    assert_eq!(build(&folder, code).says, "12\n");
    let after = build(&folder, &code.replace("n * 2", "n * 3"));
    // double itself, and total, which has a copy of it.
    assert_eq!((after.made, after.reused, after.says.as_str()), (2, 1, "18\n"));
}

#[test]
fn a_cache_that_cannot_be_used_does_not_stop_the_build() {
    let folder = folder("broken");
    build(&folder, TWO);
    for kept in fs::read_dir(folder.join("kept")).unwrap() {
        let path = kept.unwrap().path();
        let mut bytes = fs::read(&path).unwrap();
        let middle = bytes.len() / 2;
        bytes[middle] ^= 0xff;
        fs::write(path, bytes).unwrap();
    }
    let after = build(&folder, TWO);
    assert_eq!((after.made, after.reused, after.says.as_str()), (3, 0, "21\n"), "a damaged cache is not used");

    fs::write(folder.join("a-file"), "").unwrap();
    let nowhere = build_with(&folder, TWO, folder.join("a-file").join("x").to_str().unwrap());
    assert_eq!((nowhere.made, nowhere.says.as_str()), (3, "21\n"));

    build_with(&folder, TWO, "off");
    let off = build_with(&folder, TWO, "off");
    assert_eq!((off.made, off.reused), (3, 0));
}

#[test]
fn many_threads_make_the_same_program_as_one() {
    let code: String = (0..60)
        .map(|i| format!("func f{i}(n is int) -> int:\n    if n <= 0:\n        return {i}\n    return n + f{i}(n - 1)\n\n"))
        .chain((0..60).map(|i| format!("print(f{i}(3))\n")))
        .collect();
    let one_program = |jobs: &str| {
        let folder = folder(&format!("jobs-{jobs}"));
        fs::write(folder.join("a.ri"), &code).unwrap();
        let mut ritsu = Command::new(env!("CARGO_BIN_EXE_ritsu"));
        ritsu.args(["build", "a.ri", "-o", "out"]).current_dir(&folder);
        ritsu.env("RITSU_CACHE", "off").env("RITSU_JOBS", jobs);
        let (ok, _, err) = output(&mut ritsu);
        assert!(ok, "{err}");
        fs::read(folder.join("out")).unwrap()
    };
    assert!(one_program("1") == one_program("8"), "the program depends on the number of threads");
}
