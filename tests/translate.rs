//! The two syntaxes: .ri for people, .ria for agents. A program means the
//! same in both, and going there and back changes nothing.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

/// A folder of its own for one test.
fn folder(name: &str) -> PathBuf {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("translate-{name}"));
    let _ = fs::remove_dir_all(&folder);
    fs::create_dir_all(&folder).unwrap();
    folder
}

fn ritsu(args: &[&str], folder: &Path) -> (bool, String, String) {
    let done = Command::new(env!("CARGO_BIN_EXE_ritsu")).args(args).current_dir(folder).output().unwrap();
    let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    (done.status.success(), text(&done.stdout), text(&done.stderr))
}

/// Translate `code` to the other syntax, back, and there again. Gives the two.
fn there_and_back(folder: &Path, code: &str, from: &str) -> (String, String) {
    let to = if from == "ri" { "ria" } else { "ri" };
    fs::write(folder.join(format!("first.{from}")), code).unwrap();
    let step = |source: String, out: String| {
        let (ok, _, err) = ritsu(&["translate", &source, "-o", &out], folder);
        assert!(ok, "{source}:\n{code}\n{err}");
        fs::read_to_string(folder.join(out)).unwrap()
    };
    let there = step(format!("first.{from}"), format!("there.{to}"));
    let back = step(format!("there.{to}"), format!("back.{from}"));
    let again = step(format!("back.{from}"), format!("again.{to}"));
    assert_eq!(there, again, "not the same after going there and back:\n{code}");
    (there, back)
}

fn run(folder: &Path, file: &str) -> (bool, String) {
    let (ok, out, err) = ritsu(&["run", file], folder);
    (ok, out + &err)
}

#[test]
fn every_test_program_says_the_same_in_both_syntaxes() {
    let folder = folder("programs");
    let mut count = 0;
    for entry in fs::read_dir(root().join("tests/programs")).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|e| e != "ri") {
            continue;
        }
        let expected = fs::read_to_string(path.with_extension("out")).unwrap();
        let (there, _) = there_and_back(&folder, &fs::read_to_string(&path).unwrap(), "ri");
        fs::write(folder.join("short.ria"), there).unwrap();
        assert_eq!(run(&folder, "short.ria"), (true, expected), "{}", path.display());
        count += 1;
    }
    assert!(count > 20);
}

#[test]
fn every_example_goes_there_and_back() {
    let folder = folder("examples");
    let mut count = 0;
    for entry in fs::read_dir(root().join("examples")).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|e| e == "ri") {
            there_and_back(&folder, &fs::read_to_string(&path).unwrap(), "ri");
            count += 1;
        }
    }
    assert!(count > 5, "found {count} examples");
}

/// What has been translated wrongly before, or nearly.
#[test]
fn awkward_programs_keep_their_meaning() {
    let cases = [
        // A function with nothing but its text, and one whose value is a text.
        "func f():\n    \"About.\"\n\nprint(1)\n",
        "func f(): \"text\"\nf()\nprint(1)\n",
        // Words that start something elsewhere, used as names.
        "func f() -> int:\n    pass = 3\n    return pass\nprint(f())\n",
        "parallel = 2\nparallel += 1\nprint(parallel)\n",
        "page = 100\npage /= 4\ndelete = 9\ndelete //= 2\nprint(page, delete)\n",
        "serve = [1, 2]\nagent = [3]\nserve[0] = agent[0]\nprint(serve)\n",
        "tool = 1\ntest = 2\ngroup = 3\nprint(tool + test + group)\n",
        // Notes where a block is on one line.
        "x = 1\nif x > 0: print(\"a\")\n# between\nelse: print(\"b\")\n",
        "try: print(\"a\")\n# between\nexcept why: print(why)\n",
        "xs = [\n    1,  # one\n    2,\n]\nprint(xs)\n",
        // Endings of lines and the mark some editors put first.
        "\u{feff}x = 1\r\nprint(x)\r\n",
        // Calls, minus and brackets.
        "a = 5\nprint(-a, a - 1, a-1, -1)\n",
        "func f(x is int) -> int:\n    return x\nprint(f(3) * 2, f((3)) - 1, [f(1)][0])\n",
        "xs = [1, 2]\nprint(len(xs), xs[0], (xs)[1])\n",
        "name = \"b\"\nprint(\"a\" + name, f\"x{name}y\", \"\"\"\ntwo\nlines\"\"\")\n",
        "print(\"it's\", \"'q'\", \"say \\\"hi\\\"\", \"a\\\\b\", \"{ }\", \"\")\n",
        "n = 0\nwhile n < 3: n += 1\nfor i in range(n):\n    pass\nprint(n)\n",
    ];
    for (i, code) in cases.iter().enumerate() {
        let folder = folder(&format!("awkward-{i}"));
        let (there, _) = there_and_back(&folder, code, "ri");
        fs::write(folder.join("short.ria"), &there).unwrap();
        // Warnings name lines, which differ between the two.
        let printed = |file| {
            let (ok, out, _) = ritsu(&["run", file], &folder);
            (ok, out)
        };
        assert_eq!(printed("short.ria"), printed("first.ri"), "{code}\nbecame\n{there}");
    }
}

#[test]
fn the_short_syntax_runs_and_becomes_the_long_one() {
    let code = "greet name \"Say hello.\"\n \"hello \"+name\n\nfor n in [\"a\" \"b\"]: print greet(n)\n";
    let folder = folder("short");
    let (there, _) = there_and_back(&folder, code, "ria");
    assert!(there.contains("func greet(name is str)"), "{there}");
    assert_eq!(run(&folder, "first.ria"), (true, "hello a\nhello b\n".to_string()));
}

/// Each of these could be read two ways, so none of them is read.
#[test]
fn what_could_mean_two_things_is_refused() {
    let cases = [
        ("f a:int\n a\nprint f 1 + 1\n", "brackets"),
        ("x=1\nprint x -1\n", "a,-b for two things"),
        ("x=1\nif x>0:\n x\n", "only the last line"),
        ("unless x\n print 1\n", "there is no \"unless\""),
    ];
    for (i, (code, said)) in cases.iter().enumerate() {
        let folder = folder(&format!("two-ways-{i}"));
        fs::write(folder.join("a.ria"), code).unwrap();
        let (ok, _, err) = ritsu(&["build", "a.ria"], &folder);
        assert!(!ok && err.contains(said), "{code}\n{err}");
    }
}

#[test]
fn errors_point_into_the_file_that_was_written() {
    let folder = folder("errors");
    fs::write(folder.join("a.ria"), "x=1\n\nprint x+\"a\"\n").unwrap();
    let (ok, _, err) = ritsu(&["build", "a.ria", "--agent"], &folder);
    assert!(!ok && err.starts_with("3:"), "{err}");
    fs::write(folder.join("b.ria"), "boom n:int\n n//0\nprint boom(1)\n").unwrap();
    let (ok, said) = run(&folder, "b.ria");
    assert!(!ok && said.contains("line 2") && said.contains("n//0"), "{said}");
}

/// A file may import one written in either syntax. With both, they must agree.
#[test]
fn files_of_both_syntaxes_work_together() {
    let folder = folder("imports");
    let write = |name: &str, code: &str| fs::write(folder.join(name), code).unwrap();
    write("main.ri", "import helpers\nprint(helpers.twice(4))\n");
    write("helpers.ria", "twice n:int -> int\n n*2\n");
    assert_eq!(run(&folder, "main.ri"), (true, "8\n".to_string()));
    write("helpers.ri", "func twice(n is int) -> int:\n    return n * 2\n");
    assert_eq!(run(&folder, "main.ri"), (true, "8\n".to_string()));
    write("helpers.ri", "func twice(n is int) -> int:\n    return n * 3\n");
    let (ok, said) = run(&folder, "main.ri");
    assert!(!ok && said.contains("are not the same program"), "{said}");
}

#[test]
fn translate_does_not_write_over_its_source() {
    let folder = folder("over");
    fs::write(folder.join("a.ri"), "print(1)\n").unwrap();
    let (ok, _, err) = ritsu(&["translate", "a.ri", "-o", "a.ri"], &folder);
    assert!(!ok && err.contains("overwrite"), "{err}");
    let (ok, out, _) = ritsu(&["translate", "a.ri"], &folder);
    assert!(ok && out == "print 1\n", "{out}");
}

#[test]
fn an_agents_rounds_are_kept_in_both_syntaxes() {
    let folder = folder("rounds");
    let code = "tool ping() -> str:\n    \"Ping.\"\n    return \"pong\"\n\nagent helper:\n    \"Be brief.\"\n    model: \"claude-opus-5-6\"\n    rounds: 12\n    tools: [ping]\n";
    let (there, back) = there_and_back(&folder, code, "ri");
    assert!(there.contains("agent helper claude-opus-5-6 12 ping \"Be brief.\""), "{there}");
    assert_eq!(back, code);
}
