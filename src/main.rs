mod ast;
mod check;
mod codegen;
mod error;
mod lexer;
mod own;
mod parser;
mod target;
mod typed;

use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::time::{SystemTime, UNIX_EPOCH};

use target::Target;

const USAGE: &str = "usage: ritsu run <file.rit>
       ritsu build <file.rit> [-o name] [--for computer] [--copies]

  --for      mac, mac-arm, linux, linux-arm or windows (default: this computer)
  --copies   also list the lines that copy a value";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let done = match args.split_first() {
        Some((command, [source])) if command == "run" => run(Path::new(source)),
        Some((command, rest)) if command == "build" => build_command(rest),
        _ => Err(USAGE.to_string()),
    };
    done.unwrap_or_else(|message| {
        eprintln!("{message}");
        ExitCode::FAILURE
    })
}

fn build_command(args: &[String]) -> Result<ExitCode, String> {
    let (mut source, mut out, mut target, mut list_copies) = (None, None, None, false);
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-o" => out = Some(PathBuf::from(args.next().ok_or(USAGE)?)),
            "--for" => target = Some(Target::named(args.next().ok_or(USAGE)?)?),
            "--copies" => list_copies = true,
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
    let copies = build(source, &out, &target)?;
    if list_copies {
        for (line, what) in copies {
            println!("line {line}: copies {what}");
        }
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

fn build(source: &Path, out: &Path, target: &Target) -> Result<Vec<codegen::Copied>, String> {
    if source.extension().is_none_or(|e| e != "rit") {
        return Err(format!("{} is not a .rit file", source.display()));
    }
    let same = |a: &Path, b: &Path| matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if a == b);
    if same(source, out) {
        return Err("the program would overwrite its own source; give -o another name".into());
    }
    let text = std::fs::read_to_string(source).map_err(|e| format!("could not read {}: {e}", source.display()))?;
    let mut program = lexer::lex(&text)
        .and_then(parser::parse)
        .and_then(|parsed| check::check(&parsed))
        .map_err(|e| e.render(&text))?;
    own::analyze(&mut program);
    let (object, copies) = codegen::object_file(&program, target.triple).map_err(|e| format!("ritsu could not make machine code: {e}"))?;

    let scratch = Scratch::new()?;
    target.link(&scratch.0, &object, out)?;
    Ok(copies)
}

fn run(source: &Path) -> Result<ExitCode, String> {
    let scratch = Scratch::new()?;
    let exe = scratch.0.join(format!("program{}", std::env::consts::EXE_SUFFIX));
    build(source, &exe, &Target::here()?)?;
    let status = Command::new(&exe).status().map_err(|e| format!("could not run the program: {e}"))?;
    Ok(match status.code() {
        Some(code) => ExitCode::from(code as u8),
        None => {
            eprintln!("the program was stopped by the system: {status}");
            ExitCode::FAILURE
        }
    })
}
