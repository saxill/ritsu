//! A program can be made of several files. "import helpers" loads helpers.ri
//! or helpers.ria from the same folder, and what is in it is used as helpers.name.
//! A few libraries come with ritsu and can be imported from any folder. A file
//! of your own with the same name is used instead.
//!
//! All files are joined into one program before it is checked. Whatever comes
//! from helpers.ri then has "helpers." in front of its name everywhere, and
//! its line numbers say which file they are in.
//!
//! The fixed values that functions can read, like LIMIT = 10, are found here
//! too. Those of the file the user runs have its name in front as well, because
//! the lines outside functions have a variable with the plain name.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::rc::Rc;

use crate::ast::{Agent, Constant, Expr, ExprKind, Func, Named, Program, Record, Stmt, StmtKind, Type};
use crate::check::{BUILT_IN, did_you_mean};
use crate::error::{Error, Result, Short, closest, err};
use crate::forms::{self, Form};
use crate::{library, parser};

/// A line number holds the number of its file above this bit.
pub const FILE: u32 = 32;

/// The libraries that come with ritsu, written in it.
pub const LIBRARIES: [(&str, &str); 6] = [
    ("agents", include_str!("../libraries/agents.ri")),
    ("approval", include_str!("../libraries/approval.ri")),
    ("db", include_str!("../libraries/db.ri")),
    ("files", include_str!("../libraries/files.ri")),
    ("shell", include_str!("../libraries/shell.ri")),
    ("web", include_str!("../libraries/web.ri")),
];

pub struct File {
    /// Without ".ri" or ".ria".
    pub name: String,
    /// Which of the two syntaxes it is written in.
    form: Form,
    text: String,
    /// Whether it is one that comes with ritsu.
    library: bool,
}

/// Every file of a program. The first one is what the user runs.
pub struct Files(Vec<File>, Vec<String>);

impl File {
    fn full_name(&self) -> String {
        let full = format!("{}.{}", self.name, self.form.ending());
        // Said this way, it is not taken for a file of that name in the folder.
        if self.library { format!("the library {full}") } else { full }
    }
}

impl Files {
    fn at(&self, line: usize) -> (usize, usize) {
        (line >> FILE, line & ((1 << FILE) - 1))
    }

    /// The name of the file a line is in, if it is not the first one, and its
    /// number and text there.
    pub fn line(&self, line: usize) -> (Option<String>, usize, &str) {
        let (index, line) = self.at(line);
        let file = &self.0[index];
        let text = file.text.lines().nth(line.saturating_sub(1)).unwrap_or("");
        ((index > 0).then(|| file.full_name()), line, text)
    }

    /// Names in a message the way they are written in the file it is about.
    pub fn as_written(&self, line: usize, msg: &str) -> String {
        let (index, _) = self.at(line);
        let own = format!("{}.", self.0[index].name);
        let mut out = String::new();
        let mut rest = msg;
        while let Some(at) = rest.find(&own) {
            let (before, after) = (&rest[..at], &rest[at + own.len()..]);
            let in_name = |c: char| c.is_alphanumeric() || c == '_';
            let starts = !before.chars().last().or(out.chars().last()).is_some_and(|c| in_name(c) || c == '.');
            let name = after.split(|c| !in_name(c)).next().unwrap_or("");
            let is_name = !name.is_empty() && name != "ri" && name != "ria";
            out += before;
            if !(starts && is_name) {
                out += &own;
            }
            rest = after;
        }
        out + rest
    }

    /// What is in the file the user runs.
    pub fn first_text(&self) -> &str {
        &self.0[0].text
    }

    /// The names of the files, with their endings.
    /// The names of files in the folder that the libraries do not use.
    pub fn passed_over(&self) -> &[String] {
        &self.1
    }

    pub fn names(&self) -> Vec<String> {
        self.0.iter().map(File::full_name).collect()
    }
}

/// What a name at the top of a file is.
#[derive(Clone, Copy, PartialEq)]
enum What {
    Func,
    Record,
    Agent,
    Constant,
}

type Names = HashMap<String, What>;

/// Start with the file the user runs.
pub fn open(source: &Path) -> std::result::Result<Files, String> {
    let text = read(source).map_err(|e| format!("could not read {}: {e}", source.display()))?;
    let name = source.file_stem().unwrap_or_default().to_string_lossy().to_string();
    let form = source.extension().and_then(|e| e.to_str()).and_then(Form::of).unwrap_or(Form::Human);
    Ok(Files(vec![File { name, form, text, library: false }], Vec::new()))
}

fn read(path: &Path) -> std::result::Result<String, String> {
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let text = String::from_utf8(bytes).map_err(|_| "it is not text, or not saved as UTF-8")?;
    // Some editors on Windows put an invisible mark at the start.
    Ok(text.strip_prefix('\u{feff}').map_or(text.clone(), str::to_string))
}

/// Read all that it imports too, and make one program of it.
pub fn join(source: &Path, files: &mut Files) -> std::result::Result<Program, Vec<Error>> {
    let folder = match source.parent() {
        Some(folder) if !folder.as_os_str().is_empty() => folder,
        _ => Path::new("."),
    };
    let listed = std::fs::read_dir(folder).into_iter().flatten().flatten().map(|entry| entry.file_name().to_string_lossy().to_string());
    let found: Vec<(String, Form)> = listed
        .filter_map(|name| name.rsplit_once('.').and_then(|(stem, ending)| Some((stem.to_string(), Form::of(ending)?))))
        .collect();
    let mut nearby: Vec<String> = found.iter().map(|(name, _)| name.clone()).collect();
    nearby.sort();
    nearby.dedup();

    let (mut programs, mut errors) = (Vec::new(), Vec::new());
    let mut index = 0;
    let mut chosen = Vec::new();
    while index < files.0.len() {
        let read = forms::lex(&files.0[index].text, files.0[index].form, index << FILE).and_then(parser::parse);
        let (form, library) = (files.0[index].form, files.0[index].library);
        let program = read.unwrap_or_else(|found| {
            errors.extend(found);
            Program::default()
        });
        // What the program imports itself, it may have made its own copy of.
        if index == 0 {
            chosen = program.imports.iter().map(|import| import.name.clone()).collect();
        }
        for import in &program.imports {
            match find(import, form, library, folder, &found, &nearby, &chosen, files) {
                Ok(Some(file)) => files.0.push(file),
                Ok(None) => {}
                Err(e) => errors.push(e),
            }
        }
        programs.push(program);
        index += 1;
    }
    // A library of your own that the other libraries pass over, as the program
    // does not import it itself.
    files.1 = files.0.iter().filter(|file| file.library && nearby.contains(&file.name) && !chosen.contains(&file.name)).map(|file| file.name.clone()).collect();
    if !errors.is_empty() {
        return Err(errors);
    }

    let names: Vec<Names> = programs.iter().map(names_of).collect();
    let shown = files.names();
    let libraries = files.0.iter().map(|file| file.library).collect();
    let mut whole = Program { files: shown.clone(), libraries, ..Default::default() };
    for (index, program) in programs.into_iter().enumerate() {
        let imports = program.imports.iter().filter_map(|i| Some((i.name.clone(), files.0.iter().skip(1).position(|f| f.name == i.name)? + 1)));
        let own = if index == 0 { String::new() } else { format!("{}.", files.0[index].name) };
        let file = &files.0[index].name;
        let resolver = Resolver { index, file, shown: &shown, own, nearby: &nearby, imports: imports.collect(), names: &names, constants: HashSet::new(), variables: HashSet::new(), errors: Vec::new() };
        errors.extend(resolver.add(program, &mut whole));
    }
    if errors.is_empty() { Ok(whole) } else { Err(errors) }
}

/// The file that is meant, unless it is loaded already. `wanted` is the syntax
/// of the file that imports it, and `by_library` says that it is a library.
fn find(import: &Named, wanted: Form, by_library: bool, folder: &Path, found: &[(String, Form)], nearby: &[String], chosen: &[String], files: &Files) -> Result<Option<File>> {
    let Named { name, line, col } = import;
    if library::MODULES.contains(&name.as_str()) {
        return err(*line, *col, format!("\"{name}\" is built in, so it needs no import")).short(format!("{name} needs no import"));
    }
    if BUILT_IN.contains(&name.as_str()) {
        return err(*line, *col, format!("\"{name}\" is built in; give the file another name")).short(format!("{name} is built in"));
    }
    // A program uses the file of that name in its folder first. A library
    // does so only if the program imports that name itself, so that a file
    // that is merely lying there changes nothing.
    // It also has to be a copy of it, with all that the library has.
    let builtin = LIBRARIES.iter().find(|(library, _)| library == name);
    let copy = |(_, text): &(&str, &str)| {
        let mine = [wanted, wanted.other()].into_iter().find_map(|form| Some((std::fs::read_to_string(folder.join(format!("{name}.{}", form.ending()))).ok()?, form)));
        mine.is_some_and(|(mine, form)| {
            let has = declared(&mine, form);
            declared(text, Form::Human).iter().all(|wanted| has.contains(wanted))
        })
    };
    let own = nearby.contains(name) && (!by_library || chosen.contains(name) && builtin.is_some_and(copy));
    let library = LIBRARIES.iter().find(|(library, _)| library == name).filter(|_| !own);
    if *name == files.0[0].name && !by_library {
        let own = files.0[0].full_name();
        return err(*line, *col, format!("{own} is the program itself; put what both files need in a third one"))
            .short(format!("{own} is the program itself"));
    }
    if let Some(loaded) = files.0.iter().find(|file| file.name == *name) {
        if loaded.library != library.is_some() {
            let own = format!("{name}.{}", if loaded.library { wanted.ending() } else { loaded.form.ending() });
            let msg = format!("{own} has the same name as a library that this program uses; give your file another name");
            return err(*line, *col, msg).short(format!("{own} clashes with a library; rename it"));
        }
        return Ok(None);
    }
    if let Some((_, text)) = library {
        return Ok(Some(File { name: name.clone(), form: Form::Human, text: text.to_string(), library: true }));
    }
    let asked = format!("{name}.{}", wanted.ending());
    if !nearby.contains(name) {
        if let Some(instead) = instead(name) {
            return err(*line, *col, format!("there is no \"{name}\" to import; {instead}")).short(format!("no {name}; {instead}"));
        }
        let meant = closest(name, nearby.iter().map(String::as_str));
        return err(*line, *col, format!("there is no {asked} in this folder{}", did_you_mean(meant)))
            .short(format!("no {asked}{}", meant.map_or(String::new(), |meant| format!("; {meant}?"))));
    }
    let there = |form| found.iter().any(|(stem, f)| stem == name && *f == form);
    let form = if there(wanted) { wanted } else { wanted.other() };
    let load = |form: Form| {
        let full = format!("{name}.{}", form.ending());
        read(&folder.join(&full)).or_else(|e| err(*line, *col, format!("could not read {full}: {e}")))
    };
    let text = load(form)?;
    // With both there, they have to be the same program.
    if form == wanted && there(wanted.other()) {
        let other = load(wanted.other())?;
        if forms::same((&text, wanted), (&other, wanted.other())) == Some(false) {
            let msg = format!("{name}.ri and {name}.ria are not the same program; keep one, or make one again with ritsu translate");
            return err(*line, *col, msg).short(format!("{name}.ri and {name}.ria differ"));
        }
    }
    Ok(Some(File { name: name.clone(), form, text, library: false }))
}

/// The names of the functions, tools, groups and agents that a file declares.
fn declared(text: &str, form: Form) -> Vec<String> {
    let Ok(program) = forms::lex(text, form, 0).and_then(parser::parse) else { return Vec::new() };
    let funcs = program.funcs.iter().map(|f| f.name.clone());
    funcs.chain(program.records.into_iter().map(|r| r.name)).chain(program.agents.into_iter().map(|a| a.name)).collect()
}

/// What does the work of something that Python programs import.
pub fn instead(module: &str) -> Option<&'static str> {
    Some(match module {
        "os" | "sys" | "shutil" | "pathlib" | "subprocess" => "file, env, args, run and exit are built in",
        "json" => "write (value -> str) to make JSON and (text -> type) to read it",
        "requests" | "urllib" | "httpx" | "aiohttp" => "http.get and http.post are built in",
        "datetime" => "time.now and time.text are built in",
        "asyncio" | "threading" | "multiprocessing" | "concurrent" => "lines under \"parallel:\" run at the same time",
        "typing" | "dataclasses" | "collections" | "enum" => "lists, dicts and groups are built in",
        "anthropic" | "openai" => "agents are built in, like agent helper:",
        _ => return None,
    })
}

fn names_of(program: &Program) -> Names {
    let mut names = Names::new();
    for stmt in &program.main {
        if let StmtKind::Assign(name, _) | StmtKind::Declare(name, ..) = &stmt.kind {
            names.insert(name.clone(), What::Constant);
        }
    }
    names.extend(program.agents.iter().map(|a| (a.name.clone(), What::Agent)));
    names.extend(program.records.iter().map(|r| (r.name.clone(), What::Record)));
    names.extend(program.funcs.iter().map(|f| (f.name.clone(), What::Func)));
    names
}

/// Gives every name in one file the form it has in the whole program.
struct Resolver<'a> {
    index: usize,
    file: &'a str,
    /// The files that are loaded, with their endings.
    shown: &'a [String],
    /// Every file that could be imported.
    nearby: &'a [String],
    /// What goes in front of this file's own names.
    own: String,
    /// The number of each file that this one imports.
    imports: HashMap<String, usize>,
    names: &'a [Names],
    /// The fixed values found so far.
    constants: HashSet<String>,
    /// The names of variables where we are now.
    variables: HashSet<String>,
    errors: Vec<Error>,
}

impl Resolver<'_> {
    fn add(mut self, program: Program, whole: &mut Program) -> Vec<Error> {
        self.constants(&program.main, whole);
        for (name, line, col) in program.named_types {
            let found = self.type_name(&name, line, col);
            whole.named_types.extend(self.note(found).map(|name| (name, line, col)));
        }
        for Record { name, mut fields, mut defaults, line, col } in program.records {
            self.taken(&name, line, col);
            fields.iter_mut().for_each(|(_, ty)| self.ty(ty));
            defaults.iter_mut().flatten().for_each(|value| self.expr(value));
            whole.records.push(Record { name: format!("{}{name}", self.own), fields, defaults, line, col });
        }
        for f in program.funcs {
            self.taken(&f.name, f.line, f.col);
            let mut f = self.func(f);
            f.name = format!("{}{}", self.own, f.name);
            whole.funcs.push(Rc::new(f));
        }
        for Agent { name, about, model, mut tools, rounds, tokens, line, col } in program.agents {
            self.taken(&name, line, col);
            tools.iter_mut().for_each(|tool| self.tool(tool));
            whole.agents.push(Agent { name: format!("{}{name}", self.own), about, model, tools, rounds, tokens, line, col });
        }
        for page in program.pages {
            let page = self.func(page);
            whole.pages.push(Rc::new(page));
        }
        if self.index == 0 {
            for test in program.tests {
                let test = self.func(test);
                whole.tests.push(Rc::new(test));
            }
            whole.main = program.main;
            self.variables = bound(&whole.main);
            self.block(&mut whole.main);
        }
        self.errors
    }

    fn note<T>(&mut self, result: Result<T>) -> Option<T> {
        result.map_err(|e| self.errors.push(e)).ok()
    }

    /// Nothing in a file can have the name of a file it imports.
    fn taken(&mut self, name: &str, line: usize, col: usize) {
        if self.imports.contains_key(name) {
            let taken = err(line, col, format!("\"{name}\" is a file that is imported here; give this another name"));
            self.note::<()>(taken.short(format!("{name} is an import")));
        }
    }

    /// Find the lines like LIMIT = 10. A file that is imported can hold no
    /// other lines outside its functions, because nothing would run them.
    fn constants(&mut self, main: &[Stmt], whole: &mut Program) {
        let is_program = self.index == 0;
        let mut uses: HashMap<String, usize> = HashMap::new();
        each_change(main, &mut |name, _| *uses.entry(name.to_string()).or_default() += 1);
        for stmt in main {
            let (line, col) = (stmt.line, stmt.col);
            let (name, ty, value) = match &stmt.kind {
                StmtKind::Assign(name, value) => (name, None, value),
                StmtKind::Declare(name, ty, Some(value)) => (name, Some(ty), value),
                _ if is_program => continue,
                _ => {
                    let msg = "this file is imported, so nothing would run this line; put it in a func. Outside a func, it can only have fixed values like LIMIT = 10";
                    self.note::<()>(err(line, col, msg).short("imported file: only funcs, groups, tools, agents, pages, tests, fixed values"));
                    continue;
                }
            };
            if uses[name] > 1 {
                if !is_program {
                    let msg = format!("\"{name}\" is given a value more than once; a value outside the functions of an imported file is fixed");
                    self.note::<()>(err(line, col, msg).short(format!("{name} set twice in imported file")));
                }
                continue;
            }
            let (mut value, mut ty) = (value.clone(), ty.cloned());
            let errors = self.errors.len();
            self.expr(&mut value);
            ty.iter_mut().for_each(|ty| self.ty(ty));
            let is_fixed = self.is_fixed(&value, &mut Vec::new());
            if is_program {
                // These lines are looked at once more, as part of the program.
                self.errors.truncate(errors);
                if !is_fixed {
                    continue;
                }
            } else if self.errors.len() == errors && !is_fixed {
                let msg = format!("\"{name}\" has to be worked out while the program runs; put this line in a func. Outside a func, an imported file can only have fixed values like LIMIT = 10");
                self.note::<()>(err(value.line, value.col, msg).short(format!("{name} is not a fixed value")));
                continue;
            }
            if !is_program {
                self.taken(name, line, col);
            }
            self.constants.insert(name.clone());
            whole.constants.push(Constant { name: format!("{}.{name}", self.file), ty, value, line, col });
        }
    }

    fn func(&mut self, f: Rc<Func>) -> Func {
        let mut f = Rc::into_inner(f).expect("nobody else has it yet");
        for (_, ty) in &mut f.params {
            self.ty(ty);
        }
        f.returns.iter_mut().for_each(|ty| self.ty(ty));
        f.defaults.iter_mut().flatten().for_each(|value| self.expr(value));
        for (name, _) in &f.params {
            self.taken(name, f.line, f.col);
        }
        self.variables = bound(&f.body);
        self.variables.extend(f.params.iter().map(|(name, _)| name.clone()));
        self.block(&mut f.body);
        self.variables.clear();
        f
    }

    fn block(&mut self, body: &mut [Stmt]) {
        for stmt in body {
            let (line, col) = (stmt.line, stmt.col);
            match &mut stmt.kind {
                StmtKind::Assign(name, value) => {
                    self.taken(name, line, col);
                    self.expr(value);
                }
                StmtKind::Declare(name, ty, value) => {
                    self.taken(name, line, col);
                    self.ty(ty);
                    value.iter_mut().for_each(|value| self.expr(value));
                }
                StmtKind::Set(place, value) => {
                    self.expr(place);
                    self.expr(value);
                }
                StmtKind::For(names, over, body) | StmtKind::ParallelFor(names, over, body) => {
                    names.iter().for_each(|n| self.taken(&n.name, n.line, n.col));
                    self.expr(over);
                    self.block(body);
                }
                StmtKind::Try(body, why, handler) => {
                    why.iter().for_each(|n| self.taken(&n.name, n.line, n.col));
                    self.block(body);
                    self.block(handler);
                }
                StmtKind::Parallel(body) => self.block(body),
                StmtKind::If(cond, then, other) => {
                    self.expr(cond);
                    self.block(then);
                    self.block(other);
                }
                StmtKind::While(cond, body) => {
                    self.expr(cond);
                    self.block(body);
                }
                StmtKind::Assert(value) | StmtKind::Expr(value) => self.expr(value),
                StmtKind::Return(value) => value.iter_mut().for_each(|value| self.expr(value)),
                StmtKind::Serve(tools) => tools.iter_mut().for_each(|tool| self.tool(tool)),
                StmtKind::ServeOn(place) => self.expr(place),
                StmtKind::Break | StmtKind::Continue => {}
            }
        }
    }

    fn tool(&mut self, tool: &mut Named) {
        let found = match tool.name.split_once('.') {
            Some((file, name)) => self.inside(file, name, tool.line, tool.col).map(|_| ()),
            None => {
                if self.names[self.index].get(&tool.name) == Some(&What::Func) {
                    tool.name = format!("{}{}", self.own, tool.name);
                }
                Ok(())
            }
        };
        self.note(found);
    }

    /// The name of an imported file, with its ending.
    fn full_name(&self, file: &str) -> &str {
        &self.shown[self.imports[file]]
    }

    /// What file.name is.
    fn inside(&self, file: &str, name: &str, line: usize, col: usize) -> Result<What> {
        let Some(index) = self.imports.get(file) else {
            return err(line, col, format!("\"{file}\" is not imported; write \"import {file}\" at the top")).short(format!("missing import {file}"));
        };
        let names = &self.names[*index];
        names.get(name).copied().ok_or_else(|| {
            let meant = closest(name, names.keys().map(String::as_str));
            let file = self.full_name(file);
            let short = format!("no {name} in {file}{}", meant.map_or(String::new(), |meant| format!("; {meant}?")));
            err::<()>(line, col, format!("there is no \"{name}\" in {file}{}", did_you_mean(meant))).short(short).unwrap_err()
        })
    }

    /// Whether a name in this file can be used as a type. An agent's name is
    /// the type of a conversation with it.
    fn is_type(&self, name: &str) -> bool {
        matches!(self.names[self.index].get(name), Some(What::Record | What::Agent))
    }

    fn type_name(&self, name: &str, line: usize, col: usize) -> Result<String> {
        match name.split_once('.') {
            Some((file, inner)) => match self.inside(file, inner, line, col)? {
                What::Record | What::Agent => Ok(name.to_string()),
                _ => err(line, col, format!("\"{inner}\" in {} is not a group", self.full_name(file))),
            },
            None if self.is_type(name) => Ok(format!("{}{name}", self.own)),
            None => Ok(name.to_string()),
        }
    }

    /// Mistakes in these are found by `type_name`, which knows where they are.
    fn ty(&self, ty: &mut Type) {
        match ty {
            Type::Record(name) if !name.contains('.') && self.is_type(name) => {
                *name = format!("{}{name}", self.own);
            }
            Type::List(of) => self.ty(of),
            Type::Dict(key, value) => {
                self.ty(key);
                self.ty(value);
            }
            Type::Group(fields) => fields.iter_mut().for_each(|(_, ty)| self.ty(ty)),
            _ => {}
        }
    }

    /// Whether this is the name of a file, in front of a "." and something in it.
    fn file(&self, expr: &Expr) -> Option<String> {
        let ExprKind::Name(name) = &expr.kind else { return None };
        let is_other = self.variables.contains(name) || self.names[self.index].contains_key(name) || library::MODULES.contains(&name.as_str());
        let is_file = self.imports.contains_key(name) || self.nearby.contains(name) && name != self.file;
        (is_file && !is_other).then(|| name.clone())
    }

    fn expr(&mut self, expr: &mut Expr) {
        let (line, col) = (expr.line, expr.col);
        match &mut expr.kind {
            ExprKind::Name(name) => {
                if self.variables.contains(name) {
                    return;
                }
                if self.imports.contains_key(name) {
                    let msg = format!("\"{name}\" is a file; use something in it, like {name}.name");
                    self.note::<()>(err(line, col, msg).short(format!("{name} is a file")));
                } else if self.constants.contains(name) {
                    *name = format!("{}.{name}", self.file);
                } else if self.names[self.index].get(name) == Some(&What::Agent) {
                    *name = format!("{}{name}", self.own);
                }
            }
            ExprKind::Field(base, name) => match self.file(base) {
                Some(file) => {
                    let found = match self.inside(&file, name, base.line, base.col) {
                        Ok(What::Record) => err(line, col, format!("\"{name}\" is a group; make one with {file}.{name}(...)")),
                        other => other.map(|_| format!("{file}.{name}")),
                    };
                    if let Some(name) = self.note(found) {
                        *expr = Expr { kind: ExprKind::Name(name), line: base.line, col: base.col };
                    }
                }
                None => self.expr(base),
            },
            ExprKind::Method(base, name, args) => {
                args.iter_mut().for_each(|arg| self.expr(arg));
                match self.file(base) {
                    Some(file) => {
                        let found = match self.inside(&file, name, base.line, base.col) {
                            Ok(What::Func | What::Record | What::Agent) => Ok(format!("{file}.{name}")),
                            Ok(_) => err(line, col, format!("\"{name}\" in {} is not a function", self.full_name(&file))),
                            Err(e) => Err(e),
                        };
                        if let Some(name) = self.note(found) {
                            *expr = Expr { kind: ExprKind::Call(name, std::mem::take(args), None), line: base.line, col: base.col };
                        }
                    }
                    None => self.expr(base),
                }
            }
            ExprKind::Call(name, args, _) => {
                if matches!(self.names[self.index].get(name), Some(What::Func | What::Record | What::Agent)) {
                    *name = format!("{}{name}", self.own);
                }
                args.iter_mut().for_each(|arg| self.expr(arg));
            }
            ExprKind::Convert(value, ty) => {
                self.ty(ty);
                self.expr(value);
            }
            ExprKind::Each(each) => {
                self.expr(&mut each.over);
                let mut added = Vec::new();
                for Named { name, line, col } in &each.names {
                    self.taken(name, *line, *col);
                    if self.variables.insert(name.clone()) {
                        added.push(name.clone());
                    }
                }
                [each.key.as_mut(), Some(&mut each.item), each.only.as_mut()].into_iter().flatten().for_each(|part| self.expr(part));
                added.iter().for_each(|name| {
                    self.variables.remove(name);
                });
            }
            _ => expr.parts_mut().into_iter().for_each(|part| self.expr(part)),
        }
    }

    /// Whether this is a group, by its name in the whole program.
    fn is_group(&self, name: &str) -> bool {
        let (names, name) = match name.strip_prefix(&self.own).unwrap_or(name).split_once('.') {
            Some((file, name)) => (self.imports.get(file).map(|index| &self.names[*index]), name),
            None => (Some(&self.names[self.index]), name.strip_prefix(&self.own).unwrap_or(name)),
        };
        names.and_then(|names| names.get(name)) == Some(&What::Record)
    }

    /// Whether a value is the same every time, and working it out does nothing
    /// else. `names` are those of the loops around it, as in [x for x in xs].
    fn is_fixed(&self, expr: &Expr, names: &mut Vec<String>) -> bool {
        let is_math = |a: &Expr| matches!(&a.kind, ExprKind::Name(module) if module == "math");
        let can_be = match &expr.kind {
            ExprKind::Name(name) => name.contains('.') || names.contains(name),
            ExprKind::Field(a, _) if is_math(a) => return true,
            ExprKind::Method(a, name, args) if is_math(a) => return args.iter().all(|arg| self.is_fixed(arg, names)),
            ExprKind::Method(_, name, _) => !matches!(name.as_str(), "add" | "insert" | "pop" | "ask"),
            ExprKind::Call(name, ..) => {
                let acts = matches!(name.as_str(), "print" | "input" | "args" | "env" | "run" | "exit" | "fail");
                BUILT_IN.contains(&name.as_str()) && !acts || self.is_group(name)
            }
            ExprKind::Each(each) => {
                if !self.is_fixed(&each.over, names) {
                    return false;
                }
                let before = names.len();
                names.extend(each.names.iter().map(|n| n.name.clone()));
                let fixed = expr.parts().into_iter().skip(1).all(|part| self.is_fixed(part, names));
                names.truncate(before);
                return fixed;
            }
            _ => true,
        };
        can_be && expr.parts().into_iter().all(|part| self.is_fixed(part, names))
    }
}

/// Every name that is a variable somewhere in these lines.
fn bound(body: &[Stmt]) -> HashSet<String> {
    let mut found = HashSet::new();
    each_change(body, &mut |name, is_whole| {
        if is_whole {
            found.insert(name.to_string());
        }
    });
    found
}

/// Every time that a variable is given a value, or only a part of it is changed.
fn each_change(body: &[Stmt], found: &mut dyn FnMut(&str, bool)) {
    for stmt in body {
        let mut exprs: Vec<&Expr> = Vec::new();
        let mut blocks: Vec<&[Stmt]> = Vec::new();
        match &stmt.kind {
            StmtKind::Assign(name, value) => {
                found(name, true);
                exprs.push(value);
            }
            StmtKind::Declare(name, _, value) => {
                found(name, true);
                exprs.extend(value);
            }
            StmtKind::Set(place, value) => {
                base(place).into_iter().for_each(|name| found(name, false));
                exprs.extend([place, value]);
            }
            StmtKind::For(names, over, body) | StmtKind::ParallelFor(names, over, body) => {
                names.iter().for_each(|n| found(&n.name, true));
                exprs.push(over);
                blocks.push(body);
            }
            StmtKind::Try(body, why, handler) => {
                why.iter().for_each(|n| found(&n.name, true));
                blocks.extend([&body[..], handler]);
            }
            StmtKind::Parallel(body) => blocks.push(body),
            StmtKind::If(cond, then, other) => {
                exprs.push(cond);
                blocks.extend([&then[..], other]);
            }
            StmtKind::While(cond, body) => {
                exprs.push(cond);
                blocks.push(body);
            }
            StmtKind::Assert(value) | StmtKind::Expr(value) | StmtKind::ServeOn(value) => exprs.push(value),
            StmtKind::Return(value) => exprs.extend(value),
            StmtKind::Break | StmtKind::Continue | StmtKind::Serve(_) => {}
        }
        for expr in exprs {
            expr.each(&mut |e| match &e.kind {
                // These change what they belong to.
                ExprKind::Method(place, name, _) if matches!(name.as_str(), "add" | "insert" | "pop" | "ask") => {
                    base(place).into_iter().for_each(|name| found(name, false));
                }
                _ => {}
            });
        }
        blocks.into_iter().for_each(|body| each_change(body, found));
    }
}

/// The variable that a place is a part of.
fn base(place: &Expr) -> Option<&str> {
    match &place.kind {
        ExprKind::Name(name) => Some(name),
        ExprKind::Field(inner, _) | ExprKind::Index(inner, _) => base(inner),
        _ => None,
    }
}
