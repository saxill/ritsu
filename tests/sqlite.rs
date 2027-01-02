//! The "sqlite" functions, through programs that are built and run.
use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn folder(name: &str) -> PathBuf {
    let folder = std::env::temp_dir().join(format!("ritsu-sqlite-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&folder);
    fs::create_dir_all(&folder).unwrap();
    folder
}

/// Run a program in a folder of its own; what it printed and what it complained of.
fn run(name: &str, code: &str) -> (String, String) {
    let folder = folder(name);
    fs::write(folder.join("main.ri"), code).unwrap();
    let done = Command::new(env!("CARGO_BIN_EXE_ritsu")).args(["run", "main.ri"]).current_dir(&folder).output().unwrap();
    (String::from_utf8_lossy(&done.stdout).into(), String::from_utf8_lossy(&done.stderr).into())
}

const TABLE: &str = "sqlite.run(\"a.db\", \"create table city (name text primary key, temp int)\")\n";

#[test]
fn what_is_put_in_comes_out_with_its_type() {
    let code = format!("group City(name is str, temp is int)\n{TABLE}print(sqlite.run(\"a.db\", \"insert into city values (?, ?), (?, ?)\", [\"Pune\", \"31\", \"Leh\", \"-4\"]))\nfor city in sqlite.query(\"a.db\", \"select * from city where temp > ? order by temp\", [\"-10\"]) -> list[City]:\n    print(city.name, city.temp + 1)\nprint(sqlite.query(\"a.db\", \"select 1.5 as f, null as n, 'a\\\"b' as s\"))\n");
    let (out, err) = run("types", &code);
    assert_eq!(out, "2\nLeh -3\nPune 32\n[{\"f\":1.5,\"n\":null,\"s\":\"a\\\"b\"}]\n", "{err}");
}

#[test]
fn a_value_is_never_read_as_sql() {
    let code = format!("{TABLE}bad = \"x'); drop table city; --\"\nsqlite.run(\"a.db\", \"insert into city values (?, 1)\", [bad])\nprint(sqlite.query(\"a.db\", \"select name from city\"))\n");
    let (out, err) = run("inject", &code);
    assert_eq!(out, "[{\"name\":\"x'); drop table city; --\"}]\n", "{err}");
}

#[test]
fn together_is_all_or_nothing() {
    let code = format!("{TABLE}add = \"insert into city values (?, ?)\"\nprint(sqlite.together(\"a.db\", [add, add], [[\"a\", \"1\"], [\"b\", \"2\"]]))\ntry:\n    sqlite.together(\"a.db\", [add, add], [[\"c\", \"3\"], [\"a\", \"1\"]])\nexcept why:\n    print(why)\nprint(sqlite.query(\"a.db\", \"select count(*) as n from city\"))\n");
    let (out, err) = run("together", &code);
    assert!(out.starts_with("2\n") && out.contains("UNIQUE") && out.ends_with("[{\"n\":2}]\n"), "{out}{err}");
}

#[test]
fn mistakes_are_said_plainly() {
    for (name, call, said) in [
        ("missing", "sqlite.query(\"none.db\", \"select 1\")", "none.db"),
        ("writes", "sqlite.query(\"a.db\", \"delete from city\")", "sqlite.run"),
        ("two", "sqlite.run(\"a.db\", \"delete from city; drop table city\")", "one statement"),
        ("count", "sqlite.run(\"a.db\", \"delete from city where name = ?\")", "1 \"?\" but 0 values"),
        ("begin", "sqlite.run(\"a.db\", \"begin\")", "sqlite.together"),
        ("syntax", "sqlite.run(\"a.db\", \"selec 1\")", "syntax error"),
        ("same", "sqlite.query(\"a.db\", \"select 1 as a, 2 as a\")", "two columns"),
    ] {
        let (_, err) = run(name, &format!("{TABLE}print({call})\n"));
        assert!(err.contains(said), "{call}: {err}");
    }
}

#[test]
fn lines_run_at_the_same_time_can_all_write() {
    let code = format!("{TABLE}parallel for n in range(20):\n    sqlite.run(\"a.db\", \"insert into city values (?, 1)\", [(n -> str)])\nprint(sqlite.query(\"a.db\", \"select count(*) as n from city\"))\n");
    let (out, err) = run("parallel", &code);
    assert_eq!(out, "[{\"n\":20}]\n", "{err}");
}

#[test]
fn together_counts_only_the_rows_it_changed() {
    let code = format!("{TABLE}print(sqlite.together(\"a.db\", [\"insert into city values ('a', 1), ('b', 2)\", \"create table u(z)\", \"create index i on city(temp)\"], [[\"\"][0:0], [\"\"][0:0], [\"\"][0:0]]))\n");
    let (out, err) = run("count", &code);
    assert_eq!(out, "2\n", "{err}");
}

#[test]
fn a_bool_can_be_read_back() {
    let code = "group T(done is bool)\nsqlite.run(\"a.db\", \"create table t(done boolean)\")\nsqlite.run(\"a.db\", \"insert into t values (?), (?), (?)\", [\"1\", (False -> str), (True -> str)])\nfor t in sqlite.query(\"a.db\", \"select * from t\") -> list[T]:\n    print(t.done)\n";
    let (out, err) = run("bool", code);
    assert_eq!(out, "True\nFalse\nTrue\n", "{err}");
}

#[test]
fn nothing_in_a_statement_is_silently_dropped() {
    let code = format!("{TABLE}sqlite.run(\"a.db\", \"delete from city\\0 where temp = 1\")\n");
    let (_, err) = run("nul", &code);
    assert!(err.contains("zero byte"), "{err}");
}
