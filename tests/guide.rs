//! "ritsu guide" has to be right: everything in it is built, and run if it can be.

use std::fs;
use std::path::Path;
use std::process::Command;

fn ritsu(args: &[&str]) -> String {
    let done = Command::new(env!("CARGO_BIN_EXE_ritsu")).args(args).output().unwrap();
    assert!(done.status.success(), "{args:?}: {}", String::from_utf8_lossy(&done.stderr));
    String::from_utf8(done.stdout).unwrap()
}

/// The programs in the guide, each with the line it starts at.
fn programs(guide: &str, fence: &str) -> Vec<(usize, String)> {
    let mut found: Vec<(usize, String)> = Vec::new();
    let mut inside = false;
    for (i, line) in guide.lines().enumerate() {
        match line {
            _ if line == fence => {
                inside = true;
                found.push((i + 1, String::new()));
            }
            "```" => inside = false,
            _ if inside => found.last_mut().unwrap().1 += &format!("{line}\n"),
            _ => {}
        }
    }
    found
}

/// After "# prints " in a program comes a line that it prints.
#[test]
fn every_program_in_the_guide_works() {
    check(&["guide"], "```ritsu", "ri", 6, 4);
}

#[test]
fn every_program_in_the_page_on_the_short_syntax_works() {
    check(&["guide", "--short"], "```ria", "ria", 2, 1);
}

fn check(args: &[&str], fence: &str, ending: &str, programs_at_least: usize, run_at_least: usize) {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("guide-{ending}"));
    // What an earlier run made would change what the programs print.
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let guide = ritsu(args);
    let programs = programs(&guide, fence);
    assert!(programs.len() >= programs_at_least, "only {} programs", programs.len());
    let mut run = 0;
    for (line, code) in programs {
        let (source, exe) = (dir.join(format!("g{line}.{ending}")), dir.join(format!("g{line}.exe")));
        fs::write(&source, &code).unwrap();
        let built = Command::new(env!("CARGO_BIN_EXE_ritsu")).arg("build").arg(&source).arg("-o").arg(&exe).output().unwrap();
        assert!(built.status.success() && built.stderr.is_empty(), "guide line {line}: {}", String::from_utf8_lossy(&built.stderr));
        let want: Vec<&str> = code.lines().filter_map(|l| l.split_once("# prints ")).map(|(_, out)| out).collect();
        if !want.is_empty() {
            let out = Command::new(&exe).current_dir(&dir).output().unwrap().stdout;
            assert_eq!(String::from_utf8(out).unwrap().lines().collect::<Vec<_>>(), want, "guide line {line}");
            run += 1;
        }
    }
    assert!(run >= run_at_least, "only {run} programs were run");
}

/// One page, so that a model can read all of it at the start of a task.
#[test]
fn the_guide_is_short() {
    let length = ritsu(&["guide"]).chars().count();
    assert!(length < 9500, "{length} characters");
    let short = ritsu(&["guide", "--short"]).chars().count();
    assert!(short < 3500, "{short} characters");
}

#[test]
fn the_skill_file_is_the_guide_for_coding_agents() {
    let (skill, guide) = (ritsu(&["guide", "--skill"]), ritsu(&["guide"]));
    let (head, rest) = skill.strip_prefix("---\n").unwrap().split_once("\n---\n").unwrap();
    let head: Vec<&str> = head.lines().collect();
    assert_eq!(head[0], "name: ritsu");
    assert!(head.len() == 2 && head[1].starts_with("description: ") && head[1].len() < 1024, "{head:?}");
    assert!(rest.ends_with(&guide), "{rest}");
}

#[test]
fn a_wrong_word_after_guide_shows_how_to_use_it() {
    let done = Command::new(env!("CARGO_BIN_EXE_ritsu")).args(["guide", "--all"]).output().unwrap();
    assert!(!done.status.success());
    assert!(String::from_utf8_lossy(&done.stderr).contains("ritsu guide [--short | --skill]"));
}
