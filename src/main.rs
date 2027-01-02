mod ast;
mod cache;
mod check;
mod codegen;
mod error;
mod files;
mod forms;
mod html;
mod lexer;
mod library;
mod opt;
mod own;
mod pages;
mod parser;
mod target;
mod typed;
mod warn;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::time::{SystemTime, UNIX_EPOCH};

use error::Reader;
use forms::Form;
use target::Target;

const USAGE: &str = "usage: ritsu run <file> [--agent] [what the program itself is given]
       ritsu test <file> [--agent]
       ritsu build <file> [-o name] [--for computer] [--copies] [--agent]
       ritsu translate <file> [-o name] [--agent]
       ritsu guide [--short | --skill]
       ritsu library [name]

  <file>     .ri is the syntax for people, .ria the short one for AI agents

  --for      mac, mac-arm, linux, linux-arm or windows (default: this computer)
  --agent    say what is wrong in as few words as possible, for AI agents
  --copies   also list the lines that copy a value

  translate  show a file in the other syntax; -o writes it to a file
  guide      the whole language on one page
  library    list the libraries, or copy one here to change it
  --short    how to write the short syntax, for AI agents
  --skill    both, as a skill file for coding agents (SKILL.md)";

const GUIDE: &str = include_str!("guide.md");
/// The short syntax, on a page of its own.
const SHORT: &str = include_str!("short.md");

/// What goes above the guide to make it a skill file.
const SKILL: &str = "---
name: ritsu
description: Write, build and fix programs in the Ritsu language (.ri and .ria files), including tools for AI apps (MCP servers) and agents. Read this before writing or changing any Ritsu code.
---
";

fn main() -> ExitCode {
    // Code that is nested deeply needs more room than a program gets at first.
    // Only what is used takes up memory.
    let work = std::thread::Builder::new().stack_size(512 << 20).spawn(commands);
    work.expect("the system refused to start a thread").join().unwrap_or(ExitCode::FAILURE)
}

fn commands() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let done = match args.split_first() {
        Some((command, rest)) if command == "run" => run_command(rest, false),
        Some((command, rest)) if command == "test" => run_command(rest, true),
        Some((command, rest)) if command == "build" => build_command(rest),
        Some((command, rest)) if command == "translate" => translate_command(rest),
        Some((command, rest)) if command == "library" => library_command(rest),
        Some((command, [])) if command == "guide" => print(GUIDE),
        Some((command, [short])) if command == "guide" && short == "--short" => print(SHORT),
        Some((command, [skill])) if command == "guide" && skill == "--skill" => print(&format!("{SKILL}\n{SHORT}\n{GUIDE}")),
        _ => Err(USAGE.to_string()),
    };
    done.unwrap_or_else(|message| {
        eprintln!("{message}");
        ExitCode::FAILURE
    })
}

/// Unlike `print!`, this can cope with a reader that stops halfway, as in "ritsu guide | head".
fn print(text: &str) -> Result<ExitCode, String> {
    let _ = std::io::stdout().write_all(text.as_bytes());
    Ok(ExitCode::SUCCESS)
}

/// "--agent" goes before or right after the file. What follows is for the program.
fn run_command(args: &[String], testing: bool) -> Result<ExitCode, String> {
    let is_flag = |at: usize| args.get(at).is_some_and(|arg| arg == "--agent");
    let (source, rest, reader) = match (is_flag(0), is_flag(1)) {
        (true, _) => (args.get(1), 2, Reader::Agent),
        (_, true) => (args.first(), 2, Reader::Agent),
        _ => (args.first(), 1, Reader::Person),
    };
    match source {
        Some(source) if !source.starts_with('-') && !(testing && args.len() > rest) => {
            run(Path::new(source), &args[rest..], testing, reader)
        }
        _ => Err(USAGE.into()),
    }
}

/// List the libraries, or copy one into this folder to be changed. The copy is
/// then what "import" finds.
fn library_command(args: &[String]) -> Result<ExitCode, String> {
    let all = files::LIBRARIES.map(|(name, _)| name).join(", ");
    match args {
        [] => print(&format!("{all}\n")),
        [name] => {
            let (_, text) = files::LIBRARIES.iter().find(|(library, _)| library == name).ok_or_else(|| format!("there is no library \"{name}\"; there are {all}"))?;
            let full = format!("{name}.ri");
            if Path::new(&format!("{name}.ria")).exists() {
                return Err(format!("{name}.ria is here already"));
            }
            let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(&full).map_err(|e| match e.kind() {
                std::io::ErrorKind::AlreadyExists => format!("{full} is here already"),
                _ => format!("could not write {full}: {e}"),
            })?;
            file.write_all(text.as_bytes()).map_err(|e| format!("could not write {full}: {e}"))?;
            print(&format!("wrote {full}; \"import {name}\" now uses this copy. Other libraries use it only with \"import {name}\" in your program too.\n"))
        }
        _ => Err(USAGE.to_string()),
    }
}

fn build_command(args: &[String]) -> Result<ExitCode, String> {
    let (mut source, mut out, mut target, mut list_copies, mut reader) = (None, None, None, false, Reader::Person);
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-o" => out = Some(PathBuf::from(args.next().ok_or(USAGE)?)),
            "--for" => target = Some(Target::named(args.next().ok_or(USAGE)?)?),
            "--copies" => list_copies = true,
            "--agent" => reader = Reader::Agent,
            _ if arg.starts_with('-') || source.is_some() => return Err(USAGE.into()),
            _ => source = Some(Path::new(arg)),
        }
    }
    let source = source.ok_or(USAGE)?;
    let target = target.map_or_else(Target::here, Ok)?;
    let out = out.unwrap_or_else(|| {
        let mut name = Path::new(".").join(source.file_stem().unwrap_or_default());
        if target.is_windows() {
            name.set_extension("exe");
        }
        name
    });
    let copies = build(source, &out, &target, false, reader)?;
    if list_copies {
        copies.iter().for_each(|copy| println!("{copy}"));
    }
    Ok(ExitCode::SUCCESS)
}

/// A new private folder for the files made along the way, removed when done.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Result<Scratch, String> {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let path = std::env::temp_dir().join(format!("ritsu-{}-{nanos}", std::process::id()));
        std::fs::create_dir(&path).map_err(|e| format!("could not make a temporary folder: {e}"))?;
        Ok(Scratch(path))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Which syntax a file is in, going by its name.
fn form_of(source: &Path) -> Result<Form, String> {
    let form = source.extension().and_then(|e| e.to_str()).and_then(Form::of);
    form.ok_or_else(|| format!("{} is not a .ri or .ria file", source.display()))
}

fn same_file(a: &Path, b: &Path) -> bool {
    matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if a == b)
}

fn translate_command(args: &[String]) -> Result<ExitCode, String> {
    let (mut source, mut out, mut reader) = (None, None, Reader::Person);
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-o" => out = Some(Path::new(args.next().ok_or(USAGE)?)),
            "--agent" => reader = Reader::Agent,
            _ if arg.starts_with('-') || source.is_some() => return Err(USAGE.into()),
            _ => source = Some(Path::new(arg)),
        }
    }
    let source = source.ok_or(USAGE)?;
    let form = form_of(source)?;
    if out.is_some_and(|out| same_file(source, out)) {
        return Err("the translation would overwrite its own source; give -o another name".into());
    }
    let files = files::open(source)?;
    let made = forms::translate(files.first_text(), form).map_err(|found| error::show(&found, "", &files, reader))?;
    let Some(out) = out else { return print(&made) };
    std::fs::write(out, made).map_err(|e| format!("could not write {}: {e}", out.display()))?;
    Ok(ExitCode::SUCCESS)
}

fn build(source: &Path, out: &Path, target: &Target, testing: bool, reader: Reader) -> Result<Vec<String>, String> {
    form_of(source)?;
    if same_file(source, out) {
        return Err("the program would overwrite its own source; give -o another name".into());
    }
    let mut files = files::open(source)?;
    let mut program = files::join(source, &mut files)
        .and_then(|joined| check::check(&joined, testing))
        .map_err(|found| error::show(&found, "", &files, reader))?;
    if program.tests.as_ref().is_some_and(Vec::is_empty) {
        let name = source.display();
        return Err(format!("{name} has no tests yet. One looks like this:\n\ntest \"adding\":\n    assert 1 + 1 == 2"));
    }
    for name in files.passed_over() {
        eprintln!("warning: there is a {name} file here, but the libraries use the built-in \"{name}\"; to make them use yours, add \"import {name}\" to your program");
    }
    let warnings = warn::warnings(&program);
    if !warnings.is_empty() {
        eprintln!("{}", error::show(&warnings, "warning", &files, reader));
    }
    own::analyze(&mut program);
    opt::optimize(&mut program);
    let cache = cache::Cache::open(source, target.triple, testing);
    let object = codegen::object_file(&program, target.triple, &cache)
        .map_err(|e| format!("ritsu could not make machine code: {e}"))?;
    if std::env::var_os("RITSU_BUILD_REPORT").is_some() {
        eprintln!("machine code: {} made, {} reused", object.made, object.reused);
    }

    let scratch = Scratch::new()?;
    target.link(&scratch.0, &object.bytes, out)?;
    let place = |line| {
        let (file, line, _) = files.line(line);
        file.map_or(String::new(), |file| file + ", ") + &format!("line {line}")
    };
    Ok(object.copies.into_iter().map(|(line, what)| format!("{}: copies {what}", place(line))).collect())
}

fn run(source: &Path, args: &[String], testing: bool, reader: Reader) -> Result<ExitCode, String> {
    let scratch = Scratch::new()?;
    let exe = scratch.0.join(format!("program{}", std::env::consts::EXE_SUFFIX));
    build(source, &exe, &Target::here()?, testing, reader)?;
    let mut command = Command::new(&exe);
    command.args(args);
    // Lets the program show the line it stopped at.
    if reader == Reader::Agent {
        command.env("RITSU_AGENT", "1");
    } else {
        command.env("RITSU_SOURCE", source);
    }
    let status = command.status().map_err(|e| format!("could not run the program: {e}"))?;
    Ok(match status.code() {
        Some(code) => ExitCode::from(code as u8),
        None => {
            eprintln!("the program was stopped by the system: {status}");
            ExitCode::FAILURE
        }
    })
}
