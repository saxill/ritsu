mod parallel;

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use crate::ast::{self, BinOp, ExprKind as A, StmtKind as S, Type};
use crate::error::{Error, Result, Short, already_reported, closest, err};
use crate::html::Place;
use crate::typed::{self, ExprKind as T, Proof, StmtKind as TS};

pub const BUILT_IN: &[&str] = &[
    "print", "len", "max", "min", "sort", "reverse", "range", "env", "abs", "round", "sum", "any", "all", "input", "args", "run", "exit",
    "fail", "ord", "chr",
];

/// Slots that certainly hold a value here. `None` means this point is never reached.
type Known = Option<HashSet<usize>>;

fn merge(a: Known, b: Known) -> Known {
    match (a, b) {
        (None, other) | (other, None) => other,
        (Some(a), Some(b)) => Some(a.intersection(&b).copied().collect()),
    }
}

/// What is being learned about the function currently being checked.
struct Scope {
    func: Option<usize>,
    names: HashMap<String, usize>,
    locals: Vec<Type>,
    known: Known,
    /// For each loop we are inside, what was known at its "break"s.
    loops: Vec<Known>,
    returned: Vec<Type>,
    /// The first "return" that gives nothing back.
    bare_return: Option<(usize, usize)>,
    /// The variables that "for" loops give each item to, and how to reach the
    /// item itself.
    loop_slots: HashMap<usize, &'static str>,
    /// Names that existed only for some lines above, and what those were.
    ended: HashMap<String, &'static str>,
    /// Names that a line with a mistake would have made. Using them is not another mistake.
    broken: HashSet<String>,
    slot_names: Vec<String>,
}

struct Checker<'a> {
    source: &'a ast::Program,
    by_name: HashMap<&'a str, usize>,
    /// The functions of the program, and after them those made for [x for x in xs].
    funcs: Vec<Rc<ast::Func>>,
    returns: Vec<Option<Type>>,
    started: Vec<bool>,
    /// Functions with a mistake in them.
    failed: Vec<bool>,
    errors: Vec<Error>,
    done: Vec<Option<typed::Func>>,
    top_level_names: HashSet<String>,
    records: typed::Records,
    /// Everything that starts with "tool", and which function each one is.
    tools: Vec<usize>,
    agents: Vec<typed::Agent>,
    /// Whether "serve" has been seen.
    serves: bool,
    /// Each tool that is served: which of `tools`, and where "serve" names it.
    served: Vec<(usize, usize, usize)>,
    /// Whether "serve on" has been seen.
    is_site: bool,
    /// Where "input" is used first.
    asks: Option<(usize, usize)>,
    /// Lines that have to run right before the one that is being checked.
    before: Vec<typed::Stmt>,
    /// Where the values are that inputs fall back on, of those being checked now.
    defaults: Vec<(usize, usize)>,
    /// What each unknown type turned out to be, where it came from, and
    /// whether that was a dict.
    unknowns: Vec<(Option<Type>, usize, usize, bool)>,
    /// What is known about each of the program's fixed values.
    fixed: Vec<Fixed>,
    /// Those that functions read from memory: type and value, in the order
    /// they have to be made in.
    constants: Vec<(Type, typed::Expr)>,
}

/// An agent, by its number, and the conversation that goes on if there is one.
struct Asked {
    agent: usize,
    talk: Option<typed::Expr>,
}

enum Fixed {
    NotYet,
    /// Being checked right now.
    Busy,
    Failed,
    /// A number, True, False or text, which is put wherever it is used.
    Plain(typed::Expr),
    /// Its place in `constants`.
    Shared(usize),
}

/// Whether running these statements can come to a question for the person: by
/// themselves, through what they call, or through the tools of an agent they
/// ask. If so, and it is through an agent, gives the tool of that agent.
fn asks_a_person(funcs: &[typed::Func], agents: &[typed::Agent], tools: &[usize], start: &[typed::Stmt]) -> Option<Option<usize>> {
    let mut seen = HashSet::new();
    let mut next: Vec<(usize, Option<usize>)> = Vec::new();
    let mut body = (start, None);
    loop {
        let (start, through) = body;
        let mut bodies = vec![start];
        let mut asks = false;
        while let Some(stmts) = bodies.pop() {
            for stmt in stmts {
                if let TS::Parallel(parallel) = &stmt.kind {
                    next.extend(parallel.jobs.iter().map(|job| (job.func, through)));
                }
                for expr in stmt.exprs() {
                    expr.visit(&mut |expr| match &expr.kind {
                        T::Runtime("rt_input", ..) => asks = true,
                        T::Call(called, _) => next.push((*called, through)),
                        T::Agent(agent, _) => next.extend(agents[*agent].tools.iter().map(|&tool| (tools[tool], through.or(Some(tools[tool]))))),
                        _ => {}
                    });
                }
                bodies.extend(stmt.bodies().into_iter().map(|body| &body[..]));
            }
        }
        if asks {
            return Some(through);
        }
        body = loop {
            let (index, through) = next.pop()?;
            if seen.insert(index) {
                break (&funcs[index].body[..], through);
            }
        };
    }
}

/// The tests in it are always checked, but only made part of the program if
/// that is only being tested.
pub fn check(source: &ast::Program, testing: bool) -> std::result::Result<typed::Program, Vec<Error>> {
    let mut checker = Checker::new(source).map_err(|e| vec![e])?;
    let defaults = checker.record_defaults();
    checker.check_tools();
    // Those of the program itself are looked at again where they are used.
    for (i, constant) in source.constants.iter().enumerate().filter(|(_, c)| c.line >> 32 > 0) {
        checker.constant(i, constant.line, constant.col).ok();
    }
    for i in 0..source.funcs.len() {
        if !checker.started[i] {
            checker.func(i);
        }
    }
    let pages = checker.check_pages();
    let mut scope = Scope::new(None);
    let before = checker.errors.len();
    let mut body = checker.block(&mut scope, &source.main);
    if checker.errors.len() == before {
        if let Err(e) = checker.finish(&mut body, &mut scope.locals) {
            checker.errors.push(e);
        }
    }
    let without_tests = checker.funcs.len();
    let mut tests = Vec::new();
    for test in &source.tests {
        if tests.iter().any(|(name, _)| *name == test.name) {
            let twice = err::<()>(test.line, test.col, format!("there are two tests called \"{}\"", test.name));
            checker.errors.extend(twice.err());
        }
        tests.push((test.name.clone(), checker.add_func(test.clone())));
    }
    if let (true, Some((line, col))) = (checker.serves, checker.asks) {
        let msg = "a program that serves an AI app can't use \"input\", because the app is what it listens to";
        checker.errors.extend(err::<()>(line, col, msg).short("no input() with serve").err());
    }
    let after_serving = source.main.iter().skip_while(|stmt| !matches!(stmt.kind, S::ServeOn(_))).nth(1);
    if let Some(after) = after_serving {
        let msg = "nothing after \"serve on\" runs; put this line before it";
        checker.errors.extend(err::<()>(after.line, after.col, msg).short("serve on goes last").err());
    }
    if !checker.errors.is_empty() {
        checker.errors.sort_by_key(|e| (e.line, e.col));
        checker.errors.dedup_by(|a, b| (a.line, a.col, &a.msg) == (b.line, b.col, &b.msg));
        return Err(checker.errors);
    }
    let main = typed::Func { name: "main".into(), locals: scope.locals, names: scope.slot_names, body, ..Default::default() };
    let mut main = if testing {
        typed::Func { name: "main".into(), body: vec![typed::Stmt::new(TS::Tests)], ..Default::default() }
    } else {
        main
    };
    let constants = std::mem::take(&mut checker.constants);
    if !testing {
        checker.done.truncate(without_tests);
    }
    let mut funcs: Vec<typed::Func> = std::mem::take(&mut checker.done).into_iter().map(Option::unwrap).collect();
    let types = constants.iter().map(|(ty, _)| ty.clone()).collect();
    share(&mut main, constants);
    // input() in the program itself is refused above. A library asks for it too,
    // from a served tool or before the serving starts.
    let mut unanswerable = Vec::new();
    let through = |tool: Option<usize>| tool.map_or(String::new(), |tool| format!(", through an agent's tool \"{}\",", checker.funcs[tool].name));
    for &(tool, line, col) in &checker.served {
        let index = checker.tools[tool];
        if let Some(agent) = asks_a_person(&funcs, &checker.agents, &checker.tools, &funcs[index].body) {
            let name = &checker.funcs[index].name;
            let msg = format!("\"{name}\"{} asks a person first, and while serving an AI app there is no one to ask", through(agent));
            unanswerable.extend(err::<()>(line, col, msg).short(format!("{name} asks; can't serve it")).err());
        }
    }
    if let (true, Some(&(_, line, col))) = (unanswerable.is_empty(), checker.served.first())
        && let Some(agent) = asks_a_person(&funcs, &checker.agents, &checker.tools, &main.body)
    {
        let msg = format!("this program{} asks a person something, and while serving an AI app there is no one to ask", through(agent));
        unanswerable.extend(err::<()>(line, col, msg).short("asks; can't serve").err());
    }
    if !unanswerable.is_empty() {
        return Err(unanswerable);
    }
    let mut tools = Vec::new();
    for index in checker.tools.clone().into_iter().chain(pages.iter().map(|page| page.func)) {
        let f = checker.funcs[index].clone();
        let mut tool = tool(&f, &mut funcs, index);
        tool.defaults = checker.default_texts(&f.params, &f.defaults).map_err(|e| vec![e])?;
        tools.push(tool);
    }
    let first_page = checker.tools.len();
    let mut program = typed::Program {
        records: checker.records,
        defaults,
        funcs,
        tools,
        agents: checker.agents,
        serves: checker.serves,
        pages,
        is_site: checker.is_site,
        main,
        constants: types,
        files: source.files.clone(),
        tests: testing.then_some(tests),
    };
    for (i, page) in program.pages.iter().enumerate() {
        let kind = match &program.funcs[page.func].returns {
            None => "nothing",
            Some(Type::Str) => "text",
            Some(ty) if *ty == html() => "html",
            Some(_) => "json",
        };
        program.tools[first_page + i].about = format!("{kind} {}", crate::pages::touches(&program, page.func));
    }
    Ok(program)
}

/// The type of h"...", a piece of a web page.
fn html() -> Type {
    Type::Record("html".into())
}

/// A piece of a page is shown as its text.
fn as_text(value: typed::Expr) -> typed::Expr {
    if value.ty != html() {
        return value;
    }
    typed::Expr { ty: Type::Str, line: value.line, kind: T::Field(Box::new(value), 0), proof: Proof::default() }
}

/// Whether this is one of a few texts that stand in the program itself.
fn is_fixed(expr: &ast::Expr) -> bool {
    match &expr.kind {
        A::Str(_) => true,
        A::Html(parts) | A::Mixed(parts) => parts.iter().all(|(part, _)| matches!(part.kind, A::Str(_))),
        A::Choose(_, a, b) => is_fixed(a) && is_fixed(b),
        _ => false,
    }
}

/// Make these values before anything else, and keep them until the end.
fn share(main: &mut typed::Func, constants: Vec<(Type, typed::Expr)>) {
    let (mut first, mut last) = (Vec::new(), Vec::new());
    for (i, (ty, value)) in constants.into_iter().enumerate() {
        let (slot, line) = (main.locals.len(), value.line);
        main.locals.push(ty.clone());
        main.names.push(String::new());
        first.push(TS::Assign(slot, value));
        first.push(TS::Share(i, local(ty.clone(), line, slot)));
        last.push(TS::Share(i, local(ty, line, slot)));
    }
    let body = std::mem::take(&mut main.body);
    main.body = first.into_iter().map(typed::Stmt::new).chain(body).chain(last.into_iter().map(typed::Stmt::new)).collect();
}

/// A value with nothing left to work out in it.
fn is_written_out(value: &typed::Expr) -> bool {
    match &value.kind {
        T::Int(_) | T::Float(_) | T::Bool(_) | T::Str(_) => true,
        T::Neg(_) | T::Convert(_) | T::List(_) | T::Dict(_) | T::Record(_) => value.parts().into_iter().all(is_written_out),
        _ => false,
    }
}

/// Work out the simple sums in a fixed value like DAY = 24 * 60 * 60 now, so
/// that functions can use the number itself.
fn folded(mut value: typed::Expr) -> typed::Expr {
    for part in value.parts_mut() {
        let whole = std::mem::replace(&mut part.kind, T::Bool(false));
        let new = folded(typed::Expr { ty: part.ty.clone(), line: part.line, kind: whole, proof: part.proof });
        part.kind = new.kind;
    }
    let new = match &value.kind {
        T::Neg(a) => match a.kind {
            T::Int(n) => n.checked_neg().map(T::Int),
            T::Float(n) => Some(T::Float(-n)),
            _ => None,
        },
        T::Convert(a) => match (&a.kind, &value.ty) {
            (T::Int(n), Type::Float) => Some(T::Float(*n as f64)),
            _ => None,
        },
        T::Binary(op, a, b) => match (op, &a.kind, &b.kind) {
            (BinOp::Add, T::Int(a), T::Int(b)) => a.checked_add(*b).map(T::Int),
            (BinOp::Sub, T::Int(a), T::Int(b)) => a.checked_sub(*b).map(T::Int),
            (BinOp::Mul, T::Int(a), T::Int(b)) => a.checked_mul(*b).map(T::Int),
            (BinOp::BitAnd, T::Int(a), T::Int(b)) => Some(T::Int(a & b)),
            (BinOp::BitOr, T::Int(a), T::Int(b)) => Some(T::Int(a | b)),
            (BinOp::BitXor, T::Int(a), T::Int(b)) => Some(T::Int(a ^ b)),
            (BinOp::Left, T::Int(a), T::Int(b @ 0..63)) => Some(a << b).filter(|made| made >> b == *a).map(T::Int),
            (BinOp::Right, T::Int(a), T::Int(b @ 0..)) => Some(T::Int(a >> b.min(&63))),
            (BinOp::Add, T::Float(a), T::Float(b)) => Some(T::Float(a + b)),
            (BinOp::Sub, T::Float(a), T::Float(b)) => Some(T::Float(a - b)),
            (BinOp::Mul, T::Float(a), T::Float(b)) => Some(T::Float(a * b)),
            (BinOp::Add, T::Str(a), T::Str(b)) => Some(T::Str(format!("{a}{b}"))),
            _ => None,
        },
        _ => None,
    };
    if let Some(new) = new {
        value.kind = new;
    }
    value
}

/// The name of something without the file it is from.
fn bare(name: &str) -> String {
    name.rsplit('.').next().unwrap_or(name).to_string()
}

/// Describe a tool, and add the function that an AI model uses it through: it
/// takes one group with all the inputs, and gives back text. Visitors open
/// pages in the same way.
fn tool(f: &ast::Func, funcs: &mut Vec<typed::Func>, index: usize) -> typed::Tool {
    let made = |ty, kind| typed::Expr { ty, line: 0, kind, proof: Proof::default() };
    let input = Type::Group(f.params.clone());
    let part = |(i, (_, ty)): (usize, &(String, Type))| made(ty.clone(), T::Field(Box::new(local(input.clone(), 0, 0)), i));
    let call = T::Call(index, f.params.iter().enumerate().map(part).collect());
    let body = match funcs[index].returns.clone() {
        None => {
            let done = made(Type::Str, T::Str(if f.page.is_some() { "" } else { "done" }.into()));
            vec![TS::Expr(made(Type::Nothing, call)), TS::Return(Some(done))]
        }
        Some(Type::Str) => vec![TS::Return(Some(made(Type::Str, call)))],
        Some(ty) if ty == html() => vec![TS::Return(Some(made(Type::Str, T::Field(Box::new(made(ty, call)), 0))))],
        Some(Type::Bool) if f.page.is_some() => {
            let word = |word: &str| Box::new(made(Type::Str, T::Str(word.into())));
            vec![TS::Return(Some(made(Type::Str, T::Choose(Box::new(made(Type::Bool, call)), word("true"), word("false")))))]
        }
        Some(ty) => vec![TS::Return(Some(made(Type::Str, T::Convert(Box::new(made(ty, call))))))],
    };
    funcs.push(typed::Func {
        // No function in the source can have this name.
        name: format!("{}.tool", f.name),
        params: 1,
        locals: vec![input.clone()],
        names: vec![String::new()],
        returns: Some(Type::Str),
        body: body.into_iter().map(typed::Stmt::new).collect(),
        ..Default::default()
    });
    // A page is known by how it is opened.
    let name = f.page.as_ref().map_or_else(|| bare(&f.name), |page| format!("{} {}", page.method, page.path));
    typed::Tool { name, about: f.about.clone(), input, defaults: Vec::new(), run: funcs.len() - 1 }
}

impl<'a> Checker<'a> {
    fn new(source: &'a ast::Program) -> Result<Checker<'a>> {
        let records = records(source)?;
        let mut by_name = HashMap::new();
        for (i, f) in source.funcs.iter().enumerate() {
            if BUILT_IN.contains(&bare(&f.name).as_str()) {
                return err(f.line, f.col, format!("\"{}\" is built in; give this function another name", f.name));
            }
            if by_name.insert(f.name.as_str(), i).is_some() || source.records.iter().any(|r| r.name == f.name) {
                return err(f.line, f.col, format!("there are two things called \"{}\"", f.name));
            }
        }
        let mut names = HashSet::new();
        for a in &source.agents {
            let name = bare(&a.name);
            if is_built_in_type(&name) || BUILT_IN.contains(&name.as_str()) || crate::library::MODULES.contains(&name.as_str()) {
                return err(a.line, a.col, format!("\"{}\" is built in; give this agent another name", a.name));
            }
            if !names.insert(&a.name) || by_name.contains_key(a.name.as_str()) || source.records.iter().any(|r| r.name == a.name) {
                return err(a.line, a.col, format!("there are two things called \"{}\"", a.name));
            }
        }
        for c in source.constants.iter().filter(|c| c.line >> 32 > 0) {
            if names.contains(&c.name) || by_name.contains_key(c.name.as_str()) || records.contains_key(&c.name) {
                return err(c.line, c.col, format!("there are two things called \"{}\"", c.name));
            }
        }
        let mut top_level_names = HashSet::new();
        assigned_names(&source.main, &mut top_level_names);
        let count = source.funcs.len();
        Ok(Checker {
            source,
            by_name,
            funcs: source.funcs.clone(),
            returns: source.funcs.iter().map(|f| f.returns.clone()).collect(),
            started: vec![false; count],
            failed: vec![false; count],
            errors: Vec::new(),
            done: (0..count).map(|_| None).collect(),
            top_level_names,
            records,
            tools: (0..count).filter(|i| source.funcs[*i].is_tool).collect(),
            agents: Vec::new(),
            serves: false,
            served: Vec::new(),
            is_site: false,
            asks: None,
            before: Vec::new(),
            defaults: Vec::new(),
            unknowns: Vec::new(),
            fixed: source.constants.iter().map(|_| Fixed::NotYet).collect(),
            constants: Vec::new(),
        })
    }
}

fn is_built_in_type(name: &str) -> bool {
    matches!(name, "int" | "float" | "bool" | "str" | "list" | "dict" | "html")
}

/// Check the types made with "group" and every use of their names.
fn records(source: &ast::Program) -> Result<typed::Records> {
    let mut records = typed::Records::new();
    for r in &source.records {
        let name = bare(&r.name);
        if is_built_in_type(&name) || BUILT_IN.contains(&name.as_str()) {
            return err(r.line, r.col, format!("\"{}\" is built in; give this type another name", r.name));
        }
        let mut seen = HashSet::new();
        if let Some((name, _)) = r.fields.iter().find(|(name, _)| !seen.insert(name)) {
            return err(r.line, r.col, format!("\"{}\" has two fields called \"{name}\"", r.name));
        }
        if records.insert(r.name.clone(), r.fields.clone()).is_some() {
            return err(r.line, r.col, format!("there are two types called \"{}\"", r.name));
        }
    }
    records.insert("html".into(), vec![("text".into(), Type::Str)]);
    // A conversation with an agent has the agent's name as its type.
    for a in &source.agents {
        records.entry(a.name.clone()).or_insert_with(|| vec![("messages".into(), Type::Str), ("used".into(), Type::Int)]);
    }
    for (name, line, col) in &source.named_types {
        if !records.contains_key(name) {
            let known = records.keys().map(String::as_str).chain(["int", "float", "bool", "str", "list", "dict"]);
            let meant = closest(name, known);
            return err(*line, *col, format!("there is no type called \"{name}\"{}", did_you_mean(meant)))
                .short(unknown("type ", name, meant));
        }
    }
    for r in &source.records {
        // Follow fields that are records themselves; a list can be empty, so it ends the chain.
        let mut waiting = vec![r.name.as_str()];
        let mut seen = HashSet::new();
        while let Some(name) = waiting.pop() {
            for inner in records[name].iter().flat_map(|(_, ty)| always_inside(ty)) {
                if inner == r.name {
                    let msg = format!("\"{0}\" contains itself, so it could never be finished; use list[{0}]", r.name);
                    return err(r.line, r.col, msg);
                }
                if seen.insert(inner) {
                    waiting.push(inner);
                }
            }
        }
    }
    Ok(records)
}

pub fn did_you_mean(meant: Option<&str>) -> String {
    meant.map_or(String::new(), |m| format!(". Did you mean \"{m}\"?"))
}

fn unknown(what: &str, name: &str, meant: Option<&str>) -> String {
    meant.map_or(format!("unknown {what}{name}"), |m| format!("unknown {what}{name} -> {m}"))
}

/// Names from other languages for things Ritsu writes differently.
fn foreign_name(name: &str) -> Option<(String, String)> {
    let new = match name {
        "true" | "TRUE" => "True",
        "false" | "FALSE" => "False",
        "None" | "null" | "nil" | "undefined" => {
            return Some((format!("there is no \"{name}\" in Ritsu"), format!("no {name}")));
        }
        _ => return None,
    };
    Some((format!("write \"{new}\" instead of \"{name}\""), format!("{name} -> {new}")))
}

/// Whether working something out calls anything.
fn calls(e: &ast::Expr) -> bool {
    match &e.kind {
        A::Int(_) | A::Float(_) | A::Bool(_) | A::Str(_) | A::Name(_) => false,
        A::Neg(a) | A::Not(a) | A::Field(a, _) => calls(a),
        A::Binary(_, a, b) | A::And(a, b) | A::Or(a, b) | A::Index(a, b) | A::In(a, b) | A::Power(a, b) => calls(a) || calls(b),
        A::List(items) => items.iter().any(calls),
        _ => true,
    }
}

/// The named groups that every value of this type contains.
fn always_inside(ty: &Type) -> Vec<&str> {
    match ty {
        Type::Record(name) => vec![name],
        Type::Group(fields) => fields.iter().flat_map(|(_, ty)| always_inside(ty)).collect(),
        _ => vec![],
    }
}

/// Names that AI models accept for tools and their inputs.
fn is_plain(name: &str) -> bool {
    name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// Something in this type that is not known yet.
fn unknown_in(ty: &Type) -> Option<usize> {
    match ty {
        Type::Unknown(id) => Some(*id),
        Type::List(of) => unknown_in(of),
        Type::Dict(key, value) => unknown_in(key).or_else(|| unknown_in(value)),
        Type::Group(fields) => fields.iter().find_map(|(_, ty)| unknown_in(ty)),
        _ => None,
    }
}

fn contains_unknown(ty: &Type, id: usize) -> bool {
    match ty {
        Type::Unknown(other) => *other == id,
        Type::List(of) => contains_unknown(of, id),
        Type::Dict(key, value) => contains_unknown(key, id) || contains_unknown(value, id),
        Type::Group(fields) => fields.iter().any(|(_, ty)| contains_unknown(ty, id)),
        _ => false,
    }
}

fn assigned_names(body: &[ast::Stmt], out: &mut HashSet<String>) {
    for stmt in body {
        match &stmt.kind {
            S::Assign(name, _) | S::Declare(name, ..) => {
                out.insert(name.clone());
            }
            S::If(_, a, b) => {
                assigned_names(a, out);
                assigned_names(b, out);
            }
            S::While(_, a) | S::For(_, _, a) | S::Parallel(a) | S::ParallelFor(_, _, a) => assigned_names(a, out),
            S::Try(a, _, b) => {
                assigned_names(a, out);
                assigned_names(b, out);
            }
            _ => {}
        }
    }
}

impl Scope {
    fn new(func: Option<usize>) -> Self {
        Scope { func, names: HashMap::new(), locals: Vec::new(), known: Some(HashSet::new()), loops: Vec::new(), returned: Vec::new(), bare_return: None, loop_slots: HashMap::new(), ended: HashMap::new(), broken: HashSet::new(), slot_names: Vec::new() }
    }

    fn add(&mut self, name: &str, ty: Type) -> usize {
        let slot = self.locals.len();
        self.locals.push(ty);
        self.names.insert(name.to_string(), slot);
        self.slot_names.push(name.to_string());
        slot
    }
}

/// Turn a whole number into a float where a float is wanted.
fn widen(value: typed::Expr, want: &Type) -> typed::Expr {
    if *want == Type::Float && value.ty == Type::Int {
        typed::Expr { ty: Type::Float, line: value.line, kind: T::Convert(Box::new(value)), proof: Proof::default() }
    } else {
        value
    }
}

fn local(ty: Type, line: usize, slot: usize) -> typed::Expr {
    typed::Expr { ty, line, kind: T::Local { slot, last: false }, proof: Proof::default() }
}

/// What agents and "serve" are made of.
impl<'a> Checker<'a> {
    /// Everything an AI model has to be told has to be there, and possible to tell.
    fn check_tools(&mut self) {
        let source = self.source;
        for f in source.funcs.iter().filter(|f| f.is_tool) {
            let checked = self.check_tool(f);
            self.note(checked);
        }
        for a in &source.agents {
            let tools = self.tool_list(&a.tools);
            self.agents.push(typed::Agent { name: bare(&a.name), about: a.about.clone(), model: a.model.clone(), tools, rounds: a.rounds, tokens: a.tokens });
        }
    }

    fn check_tool(&self, f: &ast::Func) -> Result<()> {
        if f.about.is_empty() {
            let msg = format!("say what \"{}\" does on its first line, like: \"Current weather for a city.\"", f.name);
            return err(f.line, f.col, msg).short(format!("{} needs a first line of text saying what it does", f.name));
        }
        if !is_plain(&bare(&f.name)) {
            return self.not_plain(&f.name, f.line, f.col);
        }
        self.can_be_told(&Type::Group(f.params.clone()), &format!("give \"{}\" something simpler", f.name), f.line, f.col)
    }

    fn not_plain(&self, name: &str, line: usize, col: usize) -> Result<()> {
        err(line, col, format!("an AI can only use names made of a-z, 0-9 and _, so give \"{name}\" another name"))
            .short(format!("{name}: only a-z 0-9 _ for AI"))
    }

    /// Whether an AI model can be told how to make a value of this type.
    fn can_be_told(&self, ty: &Type, instead: &str, line: usize, col: usize) -> Result<()> {
        self.look_inside(ty, &mut Vec::new(), instead, line, col)
    }

    fn look_inside(&self, ty: &Type, outside: &mut Vec<String>, instead: &str, line: usize, col: usize) -> Result<()> {
        if let Type::Dict(_, value) = ty {
            return self.look_inside(value, outside, instead, line, col);
        }
        if let Type::List(of) = ty {
            return self.look_inside(of, outside, instead, line, col);
        }
        if let Type::Record(name) = ty {
            if outside.contains(name) {
                let msg = format!("a \"{name}\" can hold another \"{name}\", and an AI can't be told how to make one; {instead}");
                return err(line, col, msg).short(format!("{name} holds {name}; too deep for AI"));
            }
            outside.push(name.clone());
        }
        for (name, ty) in self.fields(ty).unwrap_or_default() {
            if !is_plain(name) {
                return self.not_plain(name, line, col);
            }
            self.look_inside(ty, outside, instead, line, col)?;
        }
        if let Type::Record(_) = ty {
            outside.pop();
        }
        Ok(())
    }

    /// The tools with these names, as positions in `self.tools`.
    fn tool_list(&mut self, names: &[ast::Named]) -> Vec<usize> {
        let mut found = Vec::new();
        for wanted in names {
            let one = self.tool_named(wanted).and_then(|tool| {
                if found.contains(&tool) {
                    return err(wanted.line, wanted.col, format!("\"{}\" is in this list twice", wanted.name))
                        .short(format!("{} twice", wanted.name));
                }
                let same = |other: &&usize| bare(&self.source.funcs[self.tools[**other]].name) == bare(&wanted.name);
                if found.iter().find(same).is_some() {
                    return err(wanted.line, wanted.col, format!("this list has another tool called \"{}\", and a model can't tell them apart", bare(&wanted.name)))
                        .short(format!("two tools called {}", bare(&wanted.name)));
                }
                Ok(tool)
            });
            found.extend(self.note(one));
        }
        found
    }

    fn tool_named(&self, wanted: &ast::Named) -> Result<usize> {
        let ast::Named { name, line, col } = wanted;
        let index = self.by_name.get(name.as_str());
        if let Some(tool) = index.and_then(|index| self.tools.iter().position(|t| t == index)) {
            return Ok(tool);
        }
        if index.is_some() {
            return err(*line, *col, format!("\"{name}\" is a func; start it with \"tool\" instead, so that an AI can use it"))
                .short(format!("{name}: func -> tool"));
        }
        let meant = closest(name, self.tools.iter().map(|i| self.source.funcs[*i].name.as_str()));
        err(*line, *col, format!("there is no tool called \"{name}\"{}", did_you_mean(meant))).short(unknown("tool ", name, meant))
    }

    /// Which agent this is, unless a variable has the same name.
    fn agent(&self, scope: &Scope, expr: &ast::Expr) -> Option<usize> {
        let A::Name(name) = &expr.kind else { return None };
        self.source.agents.iter().position(|a| a.name == *name && !scope.names.contains_key(name))
    }

    /// The agent that this type is a conversation with.
    fn talks_with(&self, ty: &Type) -> Option<usize> {
        let Type::Record(name) = ty else { return None };
        self.source.agents.iter().position(|a| a.name == *name)
    }

    /// What is asked something: the agent itself, or a conversation with it.
    fn asked(&mut self, scope: &mut Scope, base: &ast::Expr, method: &str, line: usize, col: usize) -> Result<Option<Asked>> {
        if let Some(agent) = self.agent(scope, base) {
            return Ok(Some(Asked { agent, talk: None }));
        }
        if method != "ask" || module(scope, base).is_some() {
            return Ok(None);
        }
        if let A::Call(name, ..) = &base.kind {
            if self.source.agents.iter().any(|a| a.name == *name) {
                let msg = format!("this conversation is gone after one question; keep it first, like talk = {name}(), or write {name}.ask(\"...\")");
                return err(line, col, msg).short(format!("{name}().ask -> {name}.ask, or talk = {name}()"));
            }
        }
        let talk = self.place(scope, base)?;
        let Some(agent) = self.talks_with(&self.resolve(&talk.ty)) else {
            let ty = self.resolve(&talk.ty);
            return err(line, col, format!("{} has no \"ask\"; only agents and conversations with them do", ty.a())).short(format!("{} has no ask", ty.name()));
        };
        Ok(Some(Asked { agent, talk: Some(talk) }))
    }

    /// helper.ask("..."). If the answer is turned into another type, the model
    /// is told to answer in that form.
    #[allow(clippy::too_many_arguments)]
    fn ask(
        &mut self,
        scope: &mut Scope,
        Asked { agent, talk }: Asked,
        method: &str,
        args: &[ast::Expr],
        answer: Option<&Type>,
        line: usize,
        col: usize,
    ) -> Result<typed::Expr> {
        let made = |ty, kind| typed::Expr { ty, line, kind, proof: Proof::default() };
        if method != "ask" {
            let name = &self.source.agents[agent].name;
            if matches!(method, "start" | "chat" | "talk" | "new" | "conversation" | "session") {
                return err(line, col, format!("start a conversation with {name}(), like: talk = {name}()")).short(format!("{name}.{method} -> {name}()"));
            }
            return err(line, col, format!("an agent has no \"{method}\"; ask it something with {name}.ask(\"...\")"))
                .short(format!("{name}.{method} -> {name}.ask"));
        }
        let [question] = args else {
            return err(line, col, format!("\"ask\" takes 1 input, not {}", args.len()));
        };
        let value = self.value(scope, question)?;
        if value.ty != Type::Str {
            return err(question.line, question.col, format!("\"ask\" needs text, not {}", value.ty.a()))
                .short(format!("ask needs str, got {}", value.ty.name()));
        }
        if let Some(answer) = answer {
            self.can_be_told(answer, "ask for something simpler", line, col)?;
            if self.holds_dict(answer) {
                return err(line, col, "an AI can't answer with a dict; ask for a list of groups, like list[(name is str, value is int)]")
                    .short("no dict in answers; use a list of groups");
            }
        }
        let described = made(Type::Int, T::Agent(agent, answer.cloned()));
        Ok(made(Type::Str, match talk {
            Some(talk) => T::Ask { talk: Box::new(talk), question: Box::new(value), agent: Box::new(described) },
            None => T::Runtime("rt_agent_ask", vec![described, value], true),
        }))
    }

    fn holds_dict(&self, ty: &Type) -> bool {
        match ty {
            Type::Dict(..) => true,
            Type::List(of) => self.holds_dict(of),
            _ => self.fields(ty).is_some_and(|fields| fields.iter().any(|(_, ty)| self.holds_dict(ty))),
        }
    }

    fn serve(&mut self, names: &[ast::Named], line: usize, col: usize) -> Result<typed::Stmt> {
        if self.serves {
            return err(line, col, "a program has one \"serve\"; put all its tools in that one").short("serve twice");
        }
        if self.is_site {
            return self.serves_one(line, col);
        }
        self.serves = true;
        let tools = self.tool_list(names);
        for name in names {
            if let Ok(tool) = self.tool_named(name) {
                self.served.push((tool, name.line, name.col));
            }
        }
        self.agents.push(typed::Agent { name: "serve".into(), about: String::new(), model: String::new(), tools, rounds: 0, tokens: 0 });
        let described = typed::Expr { ty: Type::Int, line, kind: T::Agent(self.agents.len() - 1, None), proof: Proof::default() };
        let serve = T::Runtime("rt_serve", vec![described], false);
        Ok(typed::Stmt::new(TS::Expr(typed::Expr { ty: Type::Int, line, kind: serve, proof: Proof::default() })))
    }

    fn serves_one<R>(&self, line: usize, col: usize) -> Result<R> {
        err(line, col, "a program serves either an AI app or the web, not both; make two programs that import the same file").short("one serve per program")
    }

    /// serve on 8080, or on "0.0.0.0:8080"
    fn serve_on(&mut self, scope: &mut Scope, place: &ast::Expr, line: usize, col: usize) -> Result<typed::Stmt> {
        if self.serves {
            return self.serves_one(line, col);
        }
        if self.is_site {
            return err(line, col, "a program has one \"serve on\"").short("serve on twice");
        }
        self.is_site = true;
        if self.source.pages.is_empty() {
            return err(line, col, "there is no page to serve yet; write one above, like page \"/\": return \"Hello\"").short("no pages; page \"/\": return ...");
        }
        let value = self.value(scope, place)?;
        let function = match value.ty {
            Type::Int => "rt_web_port",
            Type::Str => "rt_web_at",
            _ => {
                let msg = format!("\"serve on\" takes a number like 8080 or an address like \"0.0.0.0:8080\", not {}", value.ty.a());
                return err(place.line, place.col, msg).short("serve on: int or str");
            }
        };
        let tools = (0..self.source.pages.len()).map(|i| self.tools.len() + i).collect();
        self.agents.push(typed::Agent { name: "web".into(), about: String::new(), model: String::new(), tools, rounds: 0, tokens: 0 });
        let described = typed::Expr { ty: Type::Int, line, kind: T::Agent(self.agents.len() - 1, None), proof: Proof::default() };
        let serve = T::Runtime(function, vec![described, value], true);
        scope.known = None;
        Ok(typed::Stmt { line, col, ..typed::Stmt::new(TS::Expr(typed::Expr { ty: Type::Nothing, line, kind: serve, proof: Proof::default() })) })
    }

    /// Check everything that answers visitors.
    fn check_pages(&mut self) -> Vec<typed::Page> {
        let source = self.source;
        let (mut pages, mut seen) = (Vec::new(), HashMap::new());
        for f in &source.pages {
            let page = f.page.as_ref().expect("the parser made this a page");
            let checked = self.check_page(f, page, &mut seen);
            self.note(checked);
            let func = self.add_func(f.clone());
            pages.push(typed::Page { path: page.path.clone(), func, line: f.line, col: f.col });
        }
        pages
    }

    fn check_page(&self, f: &ast::Func, page: &ast::Page, seen: &mut HashMap<String, String>) -> Result<()> {
        // Two addresses are the same if only the names in them differ.
        let mut types = f.params.iter().map(|(_, ty)| ty.name());
        let shape = page.path.split('/').map(|part| match part.strip_prefix('{') {
            Some(_) if part.ends_with("...}") => "{...}".into(),
            Some(_) => format!("{{{}}}", types.next().unwrap_or_default()),
            None => part.to_string(),
        });
        let shape = format!("{} {}", page.method, shape.collect::<Vec<_>>().join("/"));
        if let Some(other) = seen.insert(shape, page.path.clone()) {
            let same = if other == page.path { String::new() } else { format!("; \"{other}\" is the same address") };
            return err(f.line, f.col, format!("there are two pages for {} {}{same}", page.method, page.path)).short(format!("two pages: {} {}", page.method, page.path));
        }
        for (name, ty) in &f.params {
            if self.has_html(ty, &mut Vec::new()) {
                let msg = format!("a visitor can send anything, so \"{name}\" can't be html, which is shown as it is; take a str");
                return err(f.line, f.col, msg).short(format!("{name}: no html from visitors, take str"));
            }
        }
        Ok(())
    }

    fn has_html(&self, ty: &Type, seen: &mut Vec<String>) -> bool {
        match ty {
            Type::Record(name) if name == "html" => true,
            Type::Record(name) if seen.contains(name) => false,
            Type::Record(name) => {
                seen.push(name.clone());
                self.records.get(name).is_some_and(|fields| fields.iter().any(|(_, ty)| self.has_html(ty, seen)))
            }
            Type::Group(fields) => fields.iter().any(|(_, ty)| self.has_html(ty, seen)),
            Type::List(of) | Type::Dict(_, of) => self.has_html(of, seen),
            _ => false,
        }
    }
}

impl<'a> Checker<'a> {
    /// Check a function, keeping any mistakes found in it.
    fn func(&mut self, index: usize) {
        let before = self.errors.len();
        // These belong to the line that made this function be checked.
        let waiting = std::mem::take(&mut self.before);
        let checked = self.func_body(index);
        self.before = waiting;
        self.note(checked);
        if self.errors.len() > before {
            self.failed[index] = true;
            // What it gives back was worked out from lines with mistakes.
            self.returns[index] = self.funcs[index].returns.clone();
        }
    }

    /// Check a function that no line can call by its name. Gives its number.
    fn add_func(&mut self, func: Rc<ast::Func>) -> usize {
        let index = self.funcs.len();
        self.funcs.push(func);
        self.returns.push(None);
        self.started.push(true);
        self.failed.push(false);
        self.done.push(None);
        self.func(index);
        index
    }

    /// A line outside all functions like LIMIT = 10, for a function to read.
    fn constant(&mut self, at: usize, line: usize, col: usize) -> Result<typed::Expr> {
        let source = &self.source.constants[at];
        if let Fixed::NotYet = self.fixed[at] {
            self.fixed[at] = Fixed::Busy;
            let waiting = std::mem::take(&mut self.before);
            let checked = self.constant_value(source);
            self.before = waiting;
            self.fixed[at] = match self.note(checked) {
                None => Fixed::Failed,
                Some(value) => match value.kind {
                    T::Int(_) | T::Float(_) | T::Bool(_) | T::Str(_) => Fixed::Plain(value),
                    _ => {
                        self.constants.push((value.ty.clone(), value));
                        Fixed::Shared(self.constants.len() - 1)
                    }
                },
            };
        }
        let made = |ty: &Type, kind| Ok(typed::Expr { ty: ty.clone(), line, kind, proof: Proof::default() });
        match &self.fixed[at] {
            Fixed::Plain(value) => match &value.kind {
                T::Int(n) => made(&value.ty, T::Int(*n)),
                T::Float(n) => made(&value.ty, T::Float(*n)),
                T::Bool(b) => made(&value.ty, T::Bool(*b)),
                T::Str(text) => made(&value.ty, T::Str(text.clone())),
                _ => unreachable!("only these are plain"),
            },
            Fixed::Shared(index) => made(&self.constants[*index].0, T::Constant(*index)),
            Fixed::Busy => err(line, col, format!("\"{}\" needs itself to be worked out", bare(&source.name))),
            Fixed::Failed | Fixed::NotYet => already_reported(),
        }
    }

    fn constant_value(&mut self, source: &ast::Constant) -> Result<typed::Expr> {
        let mut scope = Scope::new(None);
        let mut value = self.value_for(&mut scope, &source.value, source.ty.as_ref())?;
        if let Some(ty) = &source.ty {
            value = self.given(&bare(&source.name), value, ty, source.line, source.col)?;
        }
        let mut lines = vec![typed::Stmt::new(TS::Expr(value))];
        self.finish(&mut lines, &mut scope.locals)?;
        match lines.pop() {
            Some(typed::Stmt { kind: TS::Expr(value), .. }) => Ok(value),
            _ => unreachable!("made right above"),
        }
        .map(folded)
    }

    fn note<T>(&mut self, result: Result<T>) -> Option<T> {
        result.map_err(|e| if e.is_new() { self.errors.push(e) }).ok()
    }

    fn func_body(&mut self, index: usize) -> Result<()> {
        let before = self.errors.len();
        let f = &*self.funcs[index].clone();
        self.started[index] = true;
        self.default_texts(&f.params, &f.defaults)?;
        let mut scope = Scope::new(Some(index));
        for (name, ty) in &f.params {
            if scope.names.contains_key(name) {
                return err(f.line, f.col, format!("\"{}\" has two inputs called \"{name}\"", f.name));
            }
            let slot = scope.add(name, ty.clone());
            scope.known.as_mut().unwrap().insert(slot);
        }
        let mut body = self.block(&mut scope, &f.body);
        if self.errors.len() > before {
            return already_reported();
        }

        let returns = match &f.returns {
            Some(declared) => declared.clone(),
            None => {
                let mut found = Type::Nothing;
                for ty in &scope.returned {
                    found = match (self.resolve(&found), self.resolve(ty)) {
                        (Type::Nothing, t) => t,
                        (a, b) if self.unify(&a, &b) => self.resolve(&a),
                        (a, b) if a.is_number() && b.is_number() => Type::Float,
                        (a, b) if self.agree(&a, &b).is_some() => self.agree(&a, &b).unwrap(),
                        (a, b) => {
                            let msg = format!("\"{}\" returns {} in one place and {} in another", f.name, a.a(), b.a());
                            return err(f.line, f.col, msg);
                        }
                    };
                }
                if found == Type::Float {
                    typed::each_stmt_mut(&mut body, &mut |stmt| {
                        if let TS::Return(value) = &mut stmt.kind {
                            *value = value.take().map(|v| widen(v, &Type::Float));
                        }
                    });
                }
                found
            }
        };
        // A bare "return" is only allowed when no "return" gives a value.
        if returns != Type::Nothing {
            if let Some((line, col)) = scope.bare_return {
                return err(line, col, format!("\"{}\" must return a value here", f.name));
            }
        }
        if returns == Type::Nothing && scope.known.is_some() && f.page.as_ref().is_some_and(|page| page.method == "GET") {
            return err(f.line, f.col, "this page gives nothing back, so there is nothing to see; end it with \"return\" and what to show")
                .short(format!("{} needs a return", f.name));
        }
        if returns != Type::Nothing && scope.known.is_some() {
            return err(f.line, f.col, format!("\"{}\" can reach its end without returning {}", f.name, returns.a()))
                .short(format!("{} missing return {}", f.name, returns.name()));
        }
        self.finish(&mut body, &mut scope.locals)?;
        let returns = self.resolve(&returns);
        self.returns[index] = Some(returns.clone());
        self.done[index] = Some(typed::Func {
            name: f.name.clone(),
            params: f.params.len(),
            locals: scope.locals,
            names: scope.slot_names,
            returns: (returns != Type::Nothing).then_some(returns),
            body,
            ..Default::default()
        });
        Ok(())
    }

    /// Replace every type that was unknown at first by what it turned out to be.
    fn finish(&self, body: &mut [typed::Stmt], locals: &mut [Type]) -> Result<()> {
        for ty in locals.iter_mut() {
            *ty = self.known_type(ty)?;
        }
        let mut problem = None;
        typed::each_stmt_mut(body, &mut |stmt| {
            for expr in stmt.exprs_mut() {
                expr.visit_mut(&mut |e| {
                    let mut settle = |ty: &mut Type| match self.known_type(ty) {
                        Ok(known) => *ty = known,
                        Err(e) => {
                            problem.get_or_insert(e);
                        }
                    };
                    settle(&mut e.ty);
                    if let T::Kind(ty) = &mut e.kind {
                        settle(ty);
                    }
                });
            }
        });
        problem.map_or(Ok(()), Err)
    }

    fn known_type(&self, ty: &Type) -> Result<Type> {
        let ty = self.resolve(ty);
        if let Some(id) = unknown_in(&ty) {
            let (_, line, col, is_dict) = self.unknowns[id];
            let msg = if is_dict {
                "say what this dict holds, like: ages is dict[str, int] = {}"
            } else {
                "say what this list holds, like: xs is list[int] = []"
            };
            return err(line, col, msg);
        }
        Ok(ty)
    }

    fn resolve(&self, ty: &Type) -> Type {
        match ty {
            Type::Unknown(id) => match &self.unknowns[*id].0 {
                Some(known) => self.resolve(known),
                None => ty.clone(),
            },
            Type::List(of) => Type::list(self.resolve(of)),
            Type::Dict(key, value) => Type::dict(self.resolve(key), self.resolve(value)),
            Type::Group(fields) => Type::Group(fields.iter().map(|(n, ty)| (n.clone(), self.resolve(ty))).collect()),
            _ => ty.clone(),
        }
    }

    /// Make two types the same if they can be, filling in unknown ones.
    fn unify(&mut self, a: &Type, b: &Type) -> bool {
        match (self.resolve(a), self.resolve(b)) {
            (a, b) if a == b => true,
            (Type::Unknown(id), other) | (other, Type::Unknown(id)) => {
                let circular = contains_unknown(&other, id);
                if !circular {
                    self.unknowns[id].0 = Some(other);
                }
                !circular
            }
            (Type::List(a), Type::List(b)) => self.unify(&a, &b),
            (Type::Dict(a, x), Type::Dict(b, y)) => self.unify(&a, &b) && self.unify(&x, &y),
            (Type::Group(a), Type::Group(b)) => {
                let same_names = a.len() == b.len() && a.iter().zip(&b).all(|((a, _), (b, _))| a == b);
                same_names && a.iter().zip(&b).all(|((_, a), (_, b))| self.unify(a, b))
            }
            _ => false,
        }
    }

    /// A group without a name is as good as one with a name if they hold the
    /// same things. Gives the type for both, with the name if there is one.
    /// Such values look the same in memory, so either can be used as the other.
    fn agree(&self, a: &Type, b: &Type) -> Option<Type> {
        let (a, b) = (self.resolve(a), self.resolve(b));
        match (&a, &b) {
            _ if a == b => Some(a),
            (Type::List(a), Type::List(b)) => self.agree(a, b).map(Type::list),
            (Type::Dict(a, x), Type::Dict(b, y)) if a == b => Some(Type::dict((**a).clone(), self.agree(x, y)?)),
            (Type::Group(_), Type::Record(_)) => self.agree(&b, &a),
            (Type::Record(_) | Type::Group(_), Type::Group(with)) => {
                let fields = self.fields(&a)?;
                if fields.len() != with.len() {
                    return None;
                }
                let mut merged = Vec::new();
                for ((name, ty), (other_name, other)) in fields.iter().zip(with) {
                    if name != other_name {
                        return None;
                    }
                    merged.push((name.clone(), self.agree(ty, other)?));
                }
                // A group with a name keeps exactly the types it was made with.
                if let Type::Record(_) = a {
                    return (merged == *fields).then_some(a);
                }
                Some(Type::Group(merged))
            }
            _ => None,
        }
    }

    /// What a group holds, or None if this is not a group.
    fn fields<'t>(&'t self, ty: &'t Type) -> Option<&'t [(String, Type)]> {
        match ty {
            Type::Record(name) => Some(&self.records[name]),
            Type::Group(fields) => Some(fields),
            _ => None,
        }
    }

    /// The value as the wanted type, or its own type if it does not fit.
    fn fit(&mut self, value: typed::Expr, want: &Type) -> std::result::Result<typed::Expr, Type> {
        let mut value = widen(value, &self.resolve(want));
        if self.unify(&value.ty, want) {
            return Ok(value);
        }
        if self.agree(&value.ty, want).is_none() {
            return Err(self.resolve(&value.ty));
        }
        value.ty = self.resolve(want);
        Ok(value)
    }

    /// Check every line, even after one with a mistake.
    fn block(&mut self, scope: &mut Scope, body: &[ast::Stmt]) -> Vec<typed::Stmt> {
        let mut out = Vec::new();
        for stmt in body {
            let checked = self.stmt(scope, stmt);
            if checked.is_err() {
                // Go on as if the line had worked.
                let mut names = HashSet::new();
                assigned_names(std::slice::from_ref(stmt), &mut names);
                for name in names {
                    match (scope.names.get(&name), &mut scope.known) {
                        (Some(slot), Some(known)) => {
                            known.insert(*slot);
                        }
                        (Some(_), None) => {}
                        (None, _) => {
                            scope.broken.insert(name);
                        }
                    }
                }
                if let S::Return(_) = stmt.kind {
                    scope.known = None;
                }
            }
            let first = std::mem::take(&mut self.before);
            if let Some(typed) = self.note(checked) {
                out.extend(first.into_iter().chain([typed]).map(|typed| typed::Stmt { line: stmt.line, col: stmt.col, ..typed }));
            }
        }
        out
    }

    fn condition(&mut self, scope: &mut Scope, word: &str, cond: &ast::Expr) -> Result<typed::Expr> {
        let value = self.value(scope, cond)?;
        if value.ty != Type::Bool {
            return err(cond.line, cond.col, format!("\"{word}\" needs True or False, not {}", value.ty.a()))
                .short(format!("{word} needs bool, got {}", value.ty.name()));
        }
        Ok(value)
    }

    fn stmt(&mut self, scope: &mut Scope, stmt: &ast::Stmt) -> Result<typed::Stmt> {
        let (line, col) = (stmt.line, stmt.col);
        match &stmt.kind {
            S::Assign(name, value) => {
                let slot = scope.names.get(name).copied();
                let have = slot.map(|slot| scope.locals[slot].clone());
                let value = self.value_for(scope, value, have.as_ref())?;
                let (slot, value) = match (slot, have) {
                    (Some(slot), Some(have)) => (slot, self.given(name, value, &have, line, col)?),
                    _ => (scope.add(name, value.ty.clone()), value),
                };
                if let Some(known) = &mut scope.known {
                    known.insert(slot);
                }
                Ok(typed::Stmt::new(TS::Assign(slot, value)))
            }
            S::Declare(name, ty, value) => {
                if scope.names.contains_key(name) {
                    return err(line, col, format!("\"{name}\" already exists; give it a value with \"{name} = ...\""));
                }
                let Some(value) = value else {
                    // Only the type is settled for now, so there is nothing to do.
                    scope.add(name, ty.clone());
                    return Ok(typed::Stmt::new(TS::Nothing));
                };
                let value = self.value_for(scope, value, Some(ty))?;
                let value = self.given(name, value, ty, line, col)?;
                let slot = scope.add(name, ty.clone());
                if let Some(known) = &mut scope.known {
                    known.insert(slot);
                }
                Ok(typed::Stmt::new(TS::Assign(slot, value)))
            }
            S::Set(place, value) => {
                let place = self.set_place(scope, place)?;
                if let T::Index(base, _) = &place.kind {
                    if base.ty == Type::Str {
                        return err(line, col, "text can't be changed in place; make a new text");
                    }
                }
                let want = place.ty.clone();
                let value = self.value_for(scope, value, Some(&want))?;
                match self.fit(value, &want) {
                    Ok(value) => Ok(typed::Stmt::new(TS::Set(place, value))),
                    Err(got) => {
                        err(line, col, format!("this holds {}, so it can't be given {}", self.resolve(&want).a(), got.a()))
                    }
                }
            }
            S::For(names, over, body) => self.for_loop(scope, names, over, body),
            S::Try(body, why, handler) => {
                let before = scope.known.clone();
                let body = self.block(scope, body);
                let after_body = std::mem::replace(&mut scope.known, before);
                let slot = match why {
                    Some(ast::Named { name, line, col }) => {
                        if scope.names.contains_key(name) {
                            return err(*line, *col, format!("\"{name}\" is already in use; give what went wrong another name"));
                        }
                        let slot = scope.add(name, Type::Str);
                        if let Some(known) = &mut scope.known {
                            known.insert(slot);
                        }
                        Some(slot)
                    }
                    None => None,
                };
                let handler = self.block(scope, handler);
                scope.known = merge(after_body, scope.known.take());
                if let Some(ast::Named { name, .. }) = why {
                    scope.names.remove(name);
                    scope.ended.insert(name.clone(), "\"except\"");
                }
                Ok(typed::Stmt::new(TS::Try(typed::Try { body, why: slot, handler, id: 0, shared: Vec::new() })))
            }
            S::Assert(cond) => self.assert(scope, cond, line),
            S::Parallel(body) => self.parallel(scope, body),
            S::ParallelFor(names, over, body) => self.parallel_for(scope, names, over, body, line, col),
            S::If(cond, then, other) => {
                let cond = self.condition(scope, "if", cond)?;
                let before = scope.known.clone();
                let then = self.block(scope, then);
                let after_then = std::mem::replace(&mut scope.known, before);
                let other = self.block(scope, other);
                scope.known = merge(after_then, scope.known.take());
                Ok(typed::Stmt::new(TS::If(cond, then, other)))
            }
            S::While(cond, body) => {
                let cond = self.condition(scope, "while", cond)?;
                let forever = matches!(cond.kind, T::Bool(true));
                let before = scope.known.clone();
                scope.loops.push(None);
                let body = self.block(scope, body);
                let at_breaks = scope.loops.pop().unwrap();
                // A loop that only ends by "break" knows what every "break" knew.
                scope.known = if forever { at_breaks } else { before };
                Ok(typed::Stmt::new(TS::While(cond, body)))
            }
            S::Break | S::Continue => {
                let is_break = matches!(stmt.kind, S::Break);
                let Some(exit) = scope.loops.last_mut() else {
                    let word = if is_break { "break" } else { "continue" };
                    return err(line, col, format!("\"{word}\" only works inside a loop"));
                };
                if is_break {
                    *exit = merge(exit.take(), scope.known.clone());
                }
                scope.known = None;
                Ok(typed::Stmt::new(if is_break { TS::Break } else { TS::Continue }))
            }
            S::Return(value) => {
                let Some(index) = scope.func else {
                    return err(line, col, "\"return\" only works inside a func");
                };
                let f = &*self.funcs[index].clone();
                let value = match value {
                    Some(value) => {
                        let mut value = self.value_for(scope, value, f.returns.as_ref())?;
                        if let Some(want) = &f.returns {
                            value = match self.fit(value, want) {
                                Ok(value) => value,
                                Err(got) => {
                                    let msg = format!("\"{}\" returns {}, not {}", f.name, want.a(), got.a());
                                    return err(line, col, msg).short(format!("{} returns {}, got {}", f.name, want.name(), got.name()));
                                }
                            };
                        }
                        scope.returned.push(value.ty.clone());
                        Some(value)
                    }
                    None => {
                        if f.returns.is_some() {
                            return err(line, col, format!("\"{}\" must return a value here", f.name));
                        }
                        scope.bare_return.get_or_insert((line, col));
                        None
                    }
                };
                scope.known = None;
                Ok(typed::Stmt::new(TS::Return(value)))
            }
            S::Expr(expr) => match &expr.kind {
                A::Call(name, args, None) if name == "print" => {
                    let (mut items, mut end) = (Vec::new(), None);
                    for arg in args {
                        let A::Given(input, value) = &arg.kind else {
                            items.push(as_text(self.value(scope, arg)?));
                            continue;
                        };
                        if input != "end" {
                            return err(arg.line, arg.col, format!("\"print\" has no \"{input}\"; it has only \"end\""))
                                .short(format!("print has no {input}; only end"));
                        }
                        let value = self.value(scope, value)?;
                        if value.ty != Type::Str {
                            return err(arg.line, arg.col, format!("\"end\" is text, not {}", value.ty.a()));
                        }
                        end = Some(value);
                    }
                    Ok(typed::Stmt::new(TS::Print(items, end)))
                }
                A::Call(name, args, None) if matches!(name.as_str(), "fail" | "exit") => {
                    let stop = self.stop(scope, name, args, line, col)?;
                    // Nothing after this line runs.
                    scope.known = None;
                    Ok(typed::Stmt::new(TS::Expr(stop)))
                }
                A::Method(base, name, args) if matches!(name.as_str(), "stop" | "redirect" | "file") && module(scope, base) == Some("http") => {
                    let stop = self.web(scope, name, args, line, col)?;
                    scope.known = None;
                    Ok(typed::Stmt::new(TS::Expr(stop)))
                }
                A::Method(base, name, args) if name == "insert" => self.insert(scope, base, args, expr.line, expr.col),
                A::Method(base, name, args) if name == "add" => {
                    let list = self.place(scope, base)?;
                    if let Type::Dict(key, _) = &list.ty {
                        let example = if let Type::Int = **key { "names[5]" } else { "ages[\"ada\"]" };
                        return err(expr.line, expr.col, format!("something is put in a dict by its key, like {example} = ..."))
                            .short("dict: d[key] = value, no add");
                    }
                    let Type::List(of) = list.ty.clone() else {
                        return err(expr.line, expr.col, format!("{} has no \"add\"", self.show(&list.ty).a()));
                    };
                    let [item] = args.as_slice() else {
                        return err(expr.line, expr.col, "\"add\" takes 1 input");
                    };
                    no_name(item)?;
                    let value = self.value_for(scope, item, Some(&of))?;
                    match self.fit(value, &of) {
                        Ok(value) => Ok(typed::Stmt::new(TS::Add(list, value))),
                        Err(got) => {
                            let msg = format!("this list holds {}, so it can't take {}", self.resolve(&of).name(), got.a());
                            err(item.line, item.col, msg).short(format!("list[{}], got {}", self.resolve(&of).name(), got.name()))
                        }
                    }
                }
                _ => Ok(typed::Stmt::new(TS::Expr(self.expr(scope, expr)?))),
            },
            S::Serve(names) => self.serve(names, line, col),
            S::ServeOn(place) => self.serve_on(scope, place, line, col),
        }
    }

    /// assert a == b: stops the program, showing both sides, if that is not true.
    fn assert(&mut self, scope: &mut Scope, cond: &ast::Expr, line: usize) -> Result<typed::Stmt> {
        let made = |ty, kind| typed::Expr { ty, line, kind, proof: Proof::default() };
        let (word, sides) = match &cond.kind {
            A::Binary(op, a, b) => (op.text(), Some((a, b))),
            A::In(a, b) => ("in", Some((a, b))),
            _ => ("", None),
        };
        let mut message = vec![(made(Type::Str, T::Str("assert failed".into())), typed::Look::default())];
        let mut cond = cond.clone();
        if let Some((a, b)) = sides {
            // Both sides are used twice, so what a call gives back gets a name first.
            let any_calls = calls(a) || calls(b);
            let mut sides = [a, b].map(|side| (**side).clone());
            for side in &mut sides {
                if !any_calls || matches!(side.kind, A::Int(_) | A::Float(_) | A::Bool(_) | A::Str(_)) {
                    continue;
                }
                let value = self.value(scope, side)?;
                // No name in the source has a space in it.
                let name = format!("side {}", scope.locals.len());
                let slot = scope.add(&name, value.ty.clone());
                if let Some(known) = &mut scope.known {
                    known.insert(slot);
                }
                self.before.push(typed::Stmt::new(TS::Assign(slot, value)));
                side.kind = A::Name(name);
            }
            // "[]" takes its type from the other side.
            let first = self.value(scope, &sides[0])?;
            let second = self.value_for(scope, &sides[1], Some(&first.ty))?;
            let first = self.value_for(scope, &sides[0], Some(&second.ty))?;
            for (value, before) in [(first, ": ".to_string()), (second, format!(" {word} "))] {
                let kind = made(Type::Int, T::Kind(value.ty.clone()));
                message.push((made(Type::Str, T::Str(before)), typed::Look::default()));
                message.push((made(Type::Str, T::Runtime("rt_show", vec![value, kind], false)), typed::Look::default()));
            }
            let [a, b] = sides.map(Box::new);
            cond.kind = match cond.kind {
                A::In(..) => A::In(a, b),
                A::Binary(op, ..) => A::Binary(op, a, b),
                other => other,
            };
        }
        let cond = self.condition(scope, "assert", &cond)?;
        let message = made(Type::Str, T::Mixed(message));
        let stop = made(Type::Nothing, T::Runtime("rt_fail_with", vec![message], true));
        Ok(typed::Stmt::new(TS::If(cond, Vec::new(), vec![typed::Stmt { line, ..typed::Stmt::new(TS::Expr(stop)) }])))
    }

    fn for_loop(&mut self, scope: &mut Scope, names: &[ast::Named], over: &ast::Expr, body: &[ast::Stmt]) -> Result<typed::Stmt> {
        for ast::Named { name, line, col } in names {
            if scope.names.contains_key(name) {
                return err(*line, *col, format!("\"{name}\" is already in use; give this loop another name"));
            }
        }
        let range = self.range(scope, over)?;
        if let (Some(_), [_, second]) = (&range, names) {
            return err(second.line, second.col, "\"range\" gives one number at a time, so this loop has one name");
        }
        // What each name stands for, and its type.
        let (parts, over) = match &range {
            Some(_) => (vec![(typed::Part::Position, Type::Int)], None),
            None => {
                let (parts, over) = self.loop_parts(scope, over, names.len())?;
                (parts, Some(over))
            }
        };
        let holder = over.as_ref().map(|list| {
            scope.locals.push(list.ty.clone());
            scope.slot_names.push(String::new());
            scope.locals.len() - 1
        });
        let before = scope.known.clone();
        let hint = match over.as_ref().map(|o| &o.ty) {
            Some(Type::Dict(..)) => "the dict; use the key, like ages[name]",
            _ => "the list; use the position, like items[i]",
        };
        let mut slots = Vec::new();
        for (named, (part, ty)) in names.iter().zip(parts) {
            let slot = scope.add(&named.name, ty);
            scope.loop_slots.insert(slot, hint);
            if let Some(known) = &mut scope.known {
                known.insert(slot);
            }
            slots.push((slot, part));
        }
        scope.loops.push(None);
        let body = self.block(scope, body);
        scope.loops.pop();
        scope.known = before;
        for ast::Named { name, .. } in names {
            scope.names.remove(name);
            scope.ended.insert(name.clone(), "loop");
        }
        Ok(typed::Stmt::new(match (range, over, holder) {
            (Some((start, end, step)), ..) => TS::Range { slot: slots[0].0, start, end, step, body },
            (_, Some(over), Some(holder)) => TS::For(typed::For { slots, over, holder, own_list: false, body }),
            _ => unreachable!("a loop goes through a range or a list"),
        }))
    }

    /// range(end), range(start, end) or range(start, end, step)
    #[allow(clippy::type_complexity)]
    fn range(&mut self, scope: &mut Scope, over: &ast::Expr) -> Result<Option<(typed::Expr, typed::Expr, Option<typed::Expr>)>> {
        let A::Call(called, args, None) = &over.kind else { return Ok(None) };
        if called != "range" {
            return Ok(None);
        }
        let zero = ast::Expr { kind: A::Int(0), line: over.line, col: over.col };
        let parts = match args.as_slice() {
            [end] => vec![&zero, end],
            [_, _] | [_, _, _] => args.iter().collect(),
            _ => return err(over.line, over.col, "\"range\" takes an end, or a start and an end, and then a step"),
        };
        let mut ends = Vec::new();
        for part in parts {
            no_name(part)?;
            let value = self.value(scope, part)?;
            if value.ty != Type::Int {
                return err(part.line, part.col, format!("\"range\" needs an int, not {}", self.show(&value.ty).a()));
            }
            ends.push(value);
        }
        let step = if ends.len() == 3 { ends.pop().map(folded) } else { None };
        if let Some(typed::Expr { kind: T::Int(0), .. }) = step {
            return err(args[2].line, args[2].col, "\"range\" never ends with a step of 0").short("step 0");
        }
        let end = ends.pop().unwrap();
        Ok(Some((ends.pop().unwrap(), end, step)))
    }

    /// What a loop with this many names gives each time, and what it goes through.
    fn loop_parts(&mut self, scope: &mut Scope, over: &ast::Expr, names: usize) -> Result<(Vec<(typed::Part, Type)>, typed::Expr)> {
        use typed::Part;
        if let A::Call(called, args, None) = &over.kind {
            if let ("enumerate", [list]) = (called.as_str(), args.as_slice()) {
                let list = if let A::Name(name) = &list.kind { name } else { "items" };
                return err(over.line, over.col, format!("leave out \"enumerate\"; two names give the position too: for i, x in {list}"))
                    .short(format!("no enumerate; for i, x in {list}"));
            }
        }
        let mut list = self.value(scope, over)?;
        if self.resolve(&list.ty) == Type::Str {
            let letters = T::Runtime("rt_str_chars", vec![list], false);
            list = typed::Expr { ty: Type::list(Type::Str), line: over.line, kind: letters, proof: Proof::default() };
        }
        let parts = match self.resolve(&list.ty) {
            Type::List(of) if names == 1 => vec![(Part::Item, *of)],
            Type::List(of) => vec![(Part::Position, Type::Int), (Part::Item, *of)],
            Type::Dict(key, _) if names == 1 => vec![(Part::Key, *key)],
            Type::Dict(key, value) => vec![(Part::Key, *key), (Part::Value, *value)],
            other => {
                let msg = format!("\"for\" goes through a list, dict, text or range(...), not {}", other.a());
                return err(over.line, over.col, msg);
            }
        };
        Ok((parts, list))
    }

    /// fail("...") and exit(0)
    fn stop(&mut self, scope: &mut Scope, name: &str, args: &[ast::Expr], line: usize, col: usize) -> Result<typed::Expr> {
        let (function, param, default) = if name == "fail" {
            ("rt_fail_with", ("why".to_string(), Type::Str), None)
        } else {
            ("rt_exit", ("code".to_string(), Type::Int), Some(ast::Expr { kind: A::Int(0), line, col }))
        };
        let values = self.inputs(scope, name, &[param], &[default], args, line, col)?;
        Ok(typed::Expr { ty: Type::Nothing, line, kind: T::Runtime(function, values, true), proof: Proof::default() })
    }

    /// xs.insert(position, item)
    fn insert(&mut self, scope: &mut Scope, base: &ast::Expr, args: &[ast::Expr], line: usize, col: usize) -> Result<typed::Stmt> {
        let list = self.place(scope, base)?;
        let Type::List(of) = list.ty.clone() else {
            return err(line, col, format!("{} has no \"insert\"", self.show(&list.ty).a()));
        };
        let mut values = self.inputs(scope, "insert", &[("position".into(), Type::Int), ("item".into(), *of)], &[], args, line, col)?;
        let item = values.pop().unwrap();
        Ok(typed::Stmt::new(TS::Insert(list, values.pop().unwrap(), item)))
    }

    /// A variable that already has a type is given a value.
    fn given(&mut self, name: &str, value: typed::Expr, have: &Type, line: usize, col: usize) -> Result<typed::Expr> {
        self.fit(value, have).or_else(|got| {
            err(line, col, format!("\"{name}\" is {}, so it can't be given {}", self.resolve(have).a(), got.a()))
                .short(format!("{name} is {}, got {}", self.resolve(have).name(), got.name()))
        })
    }

    /// Something that is about to be changed: a variable or a part of one.
    fn place(&mut self, scope: &mut Scope, expr: &ast::Expr) -> Result<typed::Expr> {
        let place = self.value(scope, expr)?;
        let mut base = expr;
        while let A::Field(inner, _) | A::Index(inner, _) = &base.kind {
            base = inner;
        }
        if let A::Part(..) = &base.kind {
            return err(base.line, base.col, "a part like xs[1:3] is a new list, so changing it changes nothing else").short("xs[a:b] is a copy");
        }
        let A::Name(name) = &base.kind else {
            return err(expr.line, expr.col, "this changes something nobody keeps; give it a name first");
        };
        if self.source.constants.iter().any(|c| c.name == *name) {
            let own = bare(name);
            return err(base.line, base.col, format!("\"{own}\" is a fixed value, so it can't be changed here; change a copy, like x = {name}"))
                .short(format!("{own} is fixed"));
        }
        let slot = scope.names.get(name).copied();
        if let Some(hint) = slot.and_then(|slot| scope.loop_slots.get(&slot)) {
            return err(base.line, base.col, format!("\"{name}\" is a copy, so changing it would not change {hint}"));
        }
        if let (Some(index), Some(slot)) = (scope.func, slot) {
            let f = &self.funcs[index];
            if f.name.starts_with(".rounds") && slot < f.params.len() {
                return parallel::shared(name, &self.resolve(&scope.locals[slot]), base.line, base.col);
            }
            if f.name.starts_with(".line") && slot < f.params.len() {
                return err(base.line, base.col, format!("a line of a \"parallel\" can't change \"{name}\", because the others may be reading it"))
                    .short(format!("can't change {name} in parallel"));
            }
            if f.name.starts_with('.') && slot < f.params.len() {
                return err(base.line, base.col, format!("this form can't change \"{name}\"; write a loop with \"for\""))
                    .short(format!("can't change {name} here; use a loop"));
            }
        }
        Ok(place)
    }

    /// A place that is given a value. In a dict it does not have to exist yet.
    fn set_place(&mut self, scope: &mut Scope, expr: &ast::Expr) -> Result<typed::Expr> {
        if let A::Index(base, key) = &expr.kind {
            if let A::Name(name) = &base.kind {
                // The first thing put in {} decides what it holds.
                let slot = scope.names.get(name).copied();
                if let Some(Type::Dict(want, _)) = slot.map(|slot| self.resolve(&scope.locals[slot])) {
                    if let Type::Unknown(_) = *want {
                        let key_type = self.value(scope, key)?.ty;
                        if !matches!(key_type, Type::Int | Type::Str) {
                            return err(key.line, key.col, format!("a dict is looked up by an int or a str, not {}", key_type.a()));
                        }
                        self.unify(&want, &key_type);
                    }
                }
            }
        }
        self.place(scope, expr)
    }

    fn show(&self, ty: &Type) -> Type {
        self.resolve(ty)
    }

    /// A value whose wanted type is known, so that a list like [1, 2] can
    /// become a list of floats and [] knows what it holds.
    fn value_for(&mut self, scope: &mut Scope, expr: &ast::Expr, want: Option<&Type>) -> Result<typed::Expr> {
        let want = want.map(|w| self.resolve(w));
        if let (A::List(items), Some(Type::List(of))) = (&expr.kind, &want) {
            if !matches!(**of, Type::Unknown(_)) {
                let mut values = Vec::new();
                for item in items {
                    let value = self.value_for(scope, item, Some(of))?;
                    values.push(self.fit(value, of).or_else(|got| {
                        err(item.line, item.col, format!("this list holds {}, so it can't take {}", of.name(), got.a()))
                    })?);
                }
                return Ok(typed::Expr { ty: Type::List(of.clone()), line: expr.line, kind: T::List(values), proof: Proof::default() });
            }
        }
        if let (A::Dict(items), Some(Type::Dict(key_type, value_type))) = (&expr.kind, &want) {
            if unknown_in(want.as_ref().unwrap()).is_none() {
                let mut values = Vec::new();
                for (key, value) in items {
                    for (part, ty) in [(key, key_type), (value, value_type)] {
                        let typed = self.value_for(scope, part, Some(ty))?;
                        values.push(self.fit(typed, ty).or_else(|got| {
                            let msg = format!("this dict goes from {} to {}, so it can't take {}", key_type.name(), value_type.name(), got.a());
                            err(part.line, part.col, msg).short(format!("{}, got {}", want.as_ref().unwrap().name(), got.name()))
                        })?);
                    }
                }
                return Ok(typed::Expr { ty: want.unwrap(), line: expr.line, kind: T::Dict(values), proof: Proof::default() });
            }
        }
        if let A::Each(each) = &expr.kind {
            return self.each(scope, each, want.as_ref(), expr.line, expr.col);
        }
        if let (A::Choose(cond, a, b), Some(_)) = (&expr.kind, &want) {
            return self.choose(scope, cond, [a, b], want.as_ref(), expr.line, expr.col);
        }
        if let (A::Group(given), Some(want @ (Type::Record(_) | Type::Group(_)))) = (&expr.kind, &want) {
            let fields = self.fields(want).unwrap().to_vec();
            let extra = given.iter().find(|(name, _)| !fields.iter().any(|(f, _)| f == name));
            let defaults = self.defaults_of(want);
            let missing = fields
                .iter()
                .enumerate()
                .find(|(i, (f, _))| !given.iter().any(|(name, _)| f == name) && !defaults.get(*i).is_some_and(Option::is_some))
                .map(|(_, field)| field);
            if let Type::Record(called) = want {
                if let Some((name, value)) = extra {
                    let has: Vec<&str> = fields.iter().map(|(f, _)| f.as_str()).collect();
                    return err(value.line, value.col, format!("{called} has no \"{name}\"; it has {}", has.join(", ")));
                }
                if let Some((name, _)) = missing {
                    return err(expr.line, expr.col, format!("{called} also needs \"{name}\""));
                }
            }
            if extra.is_none() && missing.is_none() {
                let mut values = Vec::new();
                for (i, (field, ty)) in fields.iter().enumerate() {
                    let Some((_, value)) = given.iter().find(|(name, _)| name == field) else {
                        values.push(self.default(defaults[i].as_ref().unwrap(), field, ty)?);
                        continue;
                    };
                    let typed = self.value_for(scope, value, Some(ty))?;
                    values.push(self.given(field, typed, ty, value.line, value.col)?);
                }
                return Ok(typed::Expr { ty: want.clone(), line: expr.line, kind: T::Record(values), proof: Proof::default() });
            }
        }
        self.value(scope, expr)
    }

    /// An expression that has to produce something.
    fn value(&mut self, scope: &mut Scope, expr: &ast::Expr) -> Result<typed::Expr> {
        let mut value = self.expr(scope, expr)?;
        value.ty = self.resolve(&value.ty);
        if value.ty == Type::Nothing {
            let name = match &expr.kind {
                A::Call(name, ..) | A::Method(_, name, _) => name.as_str(),
                _ => "this",
            };
            return err(expr.line, expr.col, format!("\"{name}\" doesn't give back a value"));
        }
        Ok(value)
    }

    fn expr(&mut self, scope: &mut Scope, expr: &ast::Expr) -> Result<typed::Expr> {
        let (line, col) = (expr.line, expr.col);
        let made = |ty, kind| Ok(typed::Expr { ty, line, kind, proof: Proof::default() });
        match &expr.kind {
            A::Int(n) => made(Type::Int, T::Int(*n)),
            A::Float(n) => made(Type::Float, T::Float(*n)),
            A::Bool(b) => made(Type::Bool, T::Bool(*b)),
            A::Str(text) => made(Type::Str, T::Str(text.clone())),
            A::Name(name) => {
                let Some(&slot) = scope.names.get(name) else {
                    if scope.broken.contains(name) {
                        return already_reported();
                    }
                    if let Some((msg, short)) = foreign_name(name) {
                        return err(line, col, msg).short(short);
                    }
                    if let Some(at) = self.source.constants.iter().position(|c| c.name == *name) {
                        return self.constant(at, line, col);
                    }
                    if self.agent(scope, expr).is_some() {
                        return err(line, col, format!("\"{name}\" is an agent; ask it something with {name}.ask(\"...\")"))
                            .short(format!("{name} -> {name}.ask(...)"));
                    }
                    if crate::library::MODULES.contains(&name.as_str()) {
                        let has = crate::library::names(name);
                        return err(line, col, format!("\"{name}\" is a set of functions; use one of them, like {name}.{}(...)", has[0]))
                            .short(format!("{name} has {}", has.join(",")));
                    }
                    let known = scope.names.keys().map(String::as_str).chain(self.source.agents.iter().map(|a| a.name.as_str()));
                    let meant = closest(name, known.chain(self.by_name.keys().copied()).chain(BUILT_IN.iter().copied()));
                    let hidden = scope.func.is_some_and(|index| self.funcs[index].name.starts_with('.'));
                    // The same for the lines around the functions of an imported file.
                    let around = |c: &ast::Constant| c.line >> 32 == line >> 32 && bare(&c.name) == *name && line >> 32 > 0;
                    let is_outside = self.top_level_names.contains(name) && line >> 32 == 0 || self.source.constants.iter().any(around);
                    let msg = if scope.func.is_some() && !hidden && is_outside {
                        format!("\"{name}\" is outside this function; pass it in as an input")
                    } else if let Some(what) = scope.ended.get(name) {
                        format!("\"{name}\" only exists inside its {what}")
                    } else if self.by_name.contains_key(name.as_str()) || BUILT_IN.contains(&name.as_str()) {
                        format!("\"{name}\" is a function; call it with \"{name}(...)\"")
                    } else {
                        let msg = format!("\"{name}\" doesn't exist{}", did_you_mean(meant));
                        return err(line, col, msg).short(unknown("", name, meant));
                    };
                    return err(line, col, msg);
                };
                if scope.known.as_ref().is_some_and(|k| !k.contains(&slot)) {
                    return err(line, col, format!("\"{name}\" might not have a value here")).short(format!("{name} maybe unset"));
                }
                Ok(local(self.resolve(&scope.locals[slot]), line, slot))
            }
            A::Neg(inner) => {
                let inner = self.value(scope, inner)?;
                if !inner.ty.is_number() {
                    return err(line, col, format!("\"-\" needs a number, not {}", inner.ty.a()));
                }
                made(inner.ty.clone(), T::Neg(Box::new(inner)))
            }
            A::Not(inner) => {
                let inner = self.value(scope, inner)?;
                if inner.ty != Type::Bool {
                    return err(line, col, format!("\"not\" needs True or False, not {}", inner.ty.a()));
                }
                made(Type::Bool, T::Not(Box::new(inner)))
            }
            A::And(a, b) | A::Or(a, b) => {
                let word = if matches!(expr.kind, A::And(..)) { "and" } else { "or" };
                let a = self.value(scope, a)?;
                let b = self.value(scope, b)?;
                if a.ty != Type::Bool || b.ty != Type::Bool {
                    let msg = format!("\"{word}\" needs True or False on both sides, not {} and {}", a.ty.name(), b.ty.name());
                    return err(line, col, msg);
                }
                let (a, b) = (Box::new(a), Box::new(b));
                made(Type::Bool, if word == "and" { T::And(a, b) } else { T::Or(a, b) })
            }
            A::Power(a, b) => {
                let (a, b) = (self.value(scope, a)?, self.value(scope, b)?);
                if !a.ty.is_number() || !b.ty.is_number() {
                    return err(line, col, format!("\"**\" needs two numbers, not {} and {}", a.ty.name(), b.ty.name()))
                        .short(format!("**: {}, {}", a.ty.name(), b.ty.name()));
                }
                if a.ty == Type::Int && b.ty == Type::Int {
                    return made(Type::Int, T::Runtime("rt_int_power", vec![a, b], true));
                }
                let (a, b) = (widen(a, &Type::Float), widen(b, &Type::Float));
                made(Type::Float, T::Runtime("rt_float_power", vec![a, b], true))
            }
            A::Mixed(parts) => {
                let mut values = Vec::new();
                for (part, look) in parts {
                    values.push((as_text(self.shown(scope, part, look)?), look.clone()));
                }
                made(Type::Str, T::Mixed(values))
            }
            A::Html(parts) => self.html(scope, parts, line, col),
            A::Choose(cond, a, b) => self.choose(scope, cond, [a, b], None, line, col),
            A::Each(each) => self.each(scope, each, None, line, col),
            A::Given(name, _) => err(line, col, format!("\"{name}\" can't be given by its name here; give the inputs in order")),
            A::Binary(op, a, b) => {
                let op = *op;
                let mut a = self.value(scope, a)?;
                let mut b = self.value(scope, b)?;
                let equality = matches!(op, BinOp::Eq | BinOp::Ne);
                let order = matches!(op, BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge);
                let text = a.ty == Type::Str && b.ty == Type::Str;
                if let (BinOp::Add, Type::List(_), Type::List(_)) = (op, &a.ty, &b.ty) {
                    let ty = if self.unify(&a.ty, &b.ty) { Some(self.resolve(&a.ty)) } else { self.agree(&a.ty, &b.ty) };
                    let Some(ty) = ty else {
                        let msg = format!("\"+\" joins two lists of the same kind, not {} and {}", a.ty.name(), b.ty.name());
                        return err(line, col, msg).short(format!("+: {}, {}", a.ty.name(), b.ty.name()));
                    };
                    a.ty = ty.clone();
                    b.ty = ty.clone();
                    return made(ty, T::Binary(op, Box::new(a), Box::new(b)));
                }
                if op == BinOp::Add && a.ty == html() && b.ty == html() {
                    let [a, b] = [a, b].map(|side| Box::new(as_text(side)));
                    let both = typed::Expr { ty: Type::Str, line, kind: T::Binary(op, a, b), proof: Proof::default() };
                    return made(html(), T::Record(vec![both]));
                }
                if op == BinOp::Mul && a.ty == Type::Int && matches!(b.ty, Type::Str | Type::List(_)) {
                    std::mem::swap(&mut a, &mut b);
                }
                if let (BinOp::Mul, Type::Int) = (op, &b.ty) {
                    let ty = a.ty.clone();
                    match &ty {
                        Type::Str => return made(ty, T::Runtime("rt_str_repeat", vec![a, b], true)),
                        Type::List(of) => {
                            let of = kind(of);
                            return made(ty, T::Runtime("rt_list_repeat", vec![a, b, of], true));
                        }
                        _ => {}
                    }
                }
                if op == BinOp::Add && !text && (a.ty == Type::Str || b.ty == Type::Str) {
                    let other = if a.ty == Type::Str { &b.ty } else { &a.ty };
                    let fix = if *other == html() {
                        "put both in one, like h\"{a}{b}\"".into()
                    } else if matches!(other, Type::Int | Type::Float | Type::Bool) {
                        format!("put the {} inside the text, like f\"... {{x}}\"", other.name())
                    } else {
                        format!("it can't join {}", other.a())
                    };
                    return err(line, col, format!("\"+\" joins text to text; {fix}"))
                        .short(format!("+: {}, {}; use f\"{{x}}\"", a.ty.name(), b.ty.name()));
                }
                if matches!(op, BinOp::BitAnd | BinOp::BitOr | BinOp::BitXor | BinOp::Left | BinOp::Right) {
                    if a.ty != Type::Int || b.ty != Type::Int {
                        let hint = match op {
                            BinOp::BitAnd if a.ty == Type::Bool => "; write \"and\"",
                            BinOp::BitOr if a.ty == Type::Bool => "; write \"or\"",
                            BinOp::BitXor if a.ty == Type::Bool => "; write \"!=\"",
                            _ => "",
                        };
                        return err(line, col, format!("\"{}\" needs two ints, not {} and {}{hint}", op.text(), a.ty.name(), b.ty.name()))
                            .short(format!("{}: {}, {}{hint}", op.text(), a.ty.name(), b.ty.name()));
                    }
                    return made(Type::Int, T::Binary(op, Box::new(a), Box::new(b)));
                }
                let numbers = a.ty.is_number() && b.ty.is_number();
                let fits = numbers || text && (op == BinOp::Add || order) || equality && (self.unify(&a.ty, &b.ty) || self.agree(&a.ty, &b.ty).is_some());
                if !fits {
                    let what = if equality { "two values of the same kind" } else { "two numbers" };
                    let msg = format!("\"{}\" needs {what}, not {} and {}", op.text(), a.ty.name(), b.ty.name());
                    return err(line, col, msg).short(format!("{}: {}, {}", op.text(), a.ty.name(), b.ty.name()));
                }
                if numbers && (op == BinOp::Div || a.ty == Type::Float || b.ty == Type::Float) {
                    a = widen(a, &Type::Float);
                    b = widen(b, &Type::Float);
                }
                let ty = if equality || order { Type::Bool } else { a.ty.clone() };
                made(ty, T::Binary(op, Box::new(a), Box::new(b)))
            }
            A::Convert(_, to) if *to == html() => {
                err(line, col, "h\"{x}\" shows any value on a page; html(x) is for a text that is a finished piece of a page").short("-> html: use h\"{x}\" or html(x)")
            }
            A::Convert(inner, to) => {
                let asked = match &inner.kind {
                    A::Method(base, name, args) if *to != Type::Str => self.asked(scope, base, name, inner.line, inner.col)?.map(|asked| (asked, name, args)),
                    _ => None,
                };
                let inner = match asked {
                    Some((asked, name, args)) => {
                        let answer = self.ask(scope, asked, name, args, Some(to), line, col)?;
                        if *to == Type::Bool {
                            let yes = typed::Expr { ty: Type::Str, line, kind: T::Str("true".into()), proof: Proof::default() };
                            return made(Type::Bool, T::Binary(BinOp::Eq, Box::new(answer), Box::new(yes)));
                        }
                        answer
                    }
                    None => self.value(scope, inner)?,
                };
                // Lists and groups become JSON.
                let to_text = *to == Type::Str && inner.ty != Type::Str;
                let from_text = inner.ty == Type::Str && *to != Type::Bool;
                if !(inner.ty.is_number() && to.is_number()) && !to_text && !from_text && inner.ty != *to {
                    return err(line, col, format!("{} can't be turned into {}", inner.ty.a(), to.a()));
                }
                if inner.ty == *to {
                    return Ok(inner);
                }
                if *to == Type::Str && inner.ty == html() {
                    return Ok(as_text(inner));
                }
                made(to.clone(), T::Convert(Box::new(inner)))
            }
            A::Call(name, args, by) => {
                if BUILT_IN.contains(&name.as_str()) {
                    return self.built_in(scope, name, args, by.as_deref(), line, col);
                }
                if by.is_some() {
                    return err(line, col, "\"by=\" only works in max, min and sort");
                }
                if let (Some(_), Some(first)) = (self.source.agents.iter().find(|a| a.name == *name), args.first()) {
                    return err(first.line, first.col, format!("a conversation starts empty, like talk = {name}(); ask one question with {name}.ask(\"...\")"))
                        .short(format!("{name}(...) -> {name}.ask(...)"));
                }
                // A program may have a func called "html" of its own.
                let is_own = name == "html" && self.by_name.contains_key("html");
                if let Some(fields) = self.records.get(name).filter(|_| !is_own).cloned() {
                    let defaults = self.defaults_of(&Type::Record(name.clone()));
                    let values = self.inputs(scope, name, &fields, &defaults, args, line, col)?;
                    return made(Type::Record(name.clone()), T::Record(values));
                }
                let Some(&index) = self.by_name.get(name.as_str()) else {
                    if matches!(name.as_str(), "str" | "int" | "float") {
                        let what = if name == "str" { "text".into() } else { format!("{} {name}", if name == "int" { "an" } else { "a" }) };
                        return err(line, col, format!("to turn a value into {what}, write (x -> {name})"));
                    }
                    if scope.broken.contains(name) {
                        return already_reported();
                    }
                    if let Some((msg, short)) = elsewhere(name) {
                        return err(line, col, msg).short(short);
                    }
                    let known = self.by_name.keys().copied().chain(BUILT_IN.iter().copied());
                    let meant = closest(name, known.chain(self.records.keys().map(String::as_str)));
                    return err(line, col, format!("there is no function called \"{name}\"{}", did_you_mean(meant)))
                        .short(unknown("", name, meant));
                };
                let f = self.funcs[index].clone();
                let values = self.inputs(scope, name, &f.params, &f.defaults, args, line, col)?;
                if !self.started[index] {
                    self.func(index);
                }
                if self.failed[index] && self.returns[index].is_none() {
                    return already_reported();
                }
                let Some(returns) = self.returns[index].clone() else {
                    let msg = format!("\"{name}\" calls itself, so state what it returns: func {name}(...) -> int:");
                    return err(line, col, msg);
                };
                made(returns, T::Call(index, values))
            }
            A::List(items) => {
                let mut values = Vec::new();
                for item in items {
                    values.push(self.value(scope, item)?);
                }
                if values.is_empty() {
                    let of = self.unknown(line, col, false);
                    return made(Type::list(of), T::List(values));
                }
                let items: Vec<&ast::Expr> = items.iter().collect();
                let (of, values) = self.same_kind(values, &items, "a list holds one kind of thing")?;
                made(Type::list(of), T::List(values))
            }
            A::Dict(items) => {
                if items.is_empty() {
                    let (key, value) = (self.unknown(line, col, true), self.unknown(line, col, true));
                    return made(Type::dict(key, value), T::Dict(Vec::new()));
                }
                let (mut keys, mut values) = (Vec::new(), Vec::new());
                for (key, value) in items {
                    let typed = self.value(scope, key)?;
                    if !matches!(typed.ty, Type::Int | Type::Str) {
                        return err(key.line, key.col, format!("a dict is looked up by an int or a str, not {}", typed.ty.a()));
                    }
                    keys.push(typed);
                    values.push(self.value(scope, value)?);
                }
                let (key_exprs, value_exprs): (Vec<&ast::Expr>, Vec<&ast::Expr>) = items.iter().map(|(k, v)| (k, v)).unzip();
                let (key, keys) = self.same_kind(keys, &key_exprs, "a dict has one kind of key")?;
                let (value, values) = self.same_kind(values, &value_exprs, "a dict holds one kind of thing")?;
                let both = keys.into_iter().zip(values).flat_map(|(k, v)| [k, v]).collect();
                made(Type::dict(key, value), T::Dict(both))
            }
            A::Group(given) => {
                let mut fields = Vec::new();
                let mut values = Vec::new();
                for (name, value) in given {
                    let value = self.value(scope, value)?;
                    fields.push((name.clone(), value.ty.clone()));
                    values.push(value);
                }
                made(Type::Group(fields), T::Record(values))
            }
            A::Field(base, field) => {
                if let Some(module) = module(scope, base) {
                    if let Some(value) = crate::library::constant(module, field) {
                        return made(Type::Float, T::Float(value));
                    }
                    return self.not_in_library(module, field, line, col);
                }
                let base = self.value(scope, base)?;
                if matches!(field.as_str(), "length" | "len" | "size") && matches!(base.ty, Type::Str | Type::List(_) | Type::Dict(..)) {
                    return err(line, col, "use len(...) to count").short(format!(".{field} -> len(x)"));
                }
                if let Some((at, count)) = field.strip_prefix('.').and_then(|field| field.split_once('/')) {
                    return self.nth(base, at.parse().unwrap(), count.parse().unwrap(), line, col);
                }
                let (index, ty) = self.field(&base.ty, field, line, col)?;
                made(ty, T::Field(Box::new(base), index))
            }
            A::Part(base, from, to) => {
                let base = self.value(scope, base)?;
                let mut parts = Vec::new();
                for (part, other) in [(from, 0), (to, i64::MAX)] {
                    let Some(part) = part else {
                        parts.push(typed::Expr { ty: Type::Int, line, kind: T::Int(other), proof: Proof::default() });
                        continue;
                    };
                    let value = self.value(scope, part)?;
                    if value.ty != Type::Int {
                        return err(part.line, part.col, format!("a position is an int, not {}", value.ty.a()));
                    }
                    parts.push(value);
                }
                let ty = base.ty.clone();
                parts.insert(0, base);
                match &ty {
                    Type::Str => made(ty, T::Runtime("rt_str_part", parts, false)),
                    Type::List(of) => {
                        parts.push(kind(of));
                        made(ty, T::Runtime("rt_list_part", parts, false))
                    }
                    other => err(line, col, format!("only a list or text has parts, not {}", other.a())),
                }
            }
            A::Index(base, index) => {
                let base = self.value(scope, base)?;
                if let Type::Dict(key, value) = base.ty.clone() {
                    let at = self.key(scope, index, &key)?;
                    return made(*value, T::Index(Box::new(base), Box::new(at)));
                }
                let at = self.value(scope, index)?;
                let ty = match &base.ty {
                    Type::List(of) => (**of).clone(),
                    Type::Str => Type::Str,
                    other => return err(line, col, format!("only a list, dict or text has things to look up, not {}", other.a())),
                };
                if at.ty != Type::Int {
                    return err(index.line, index.col, format!("a position is an int, not {}", at.ty.a()));
                }
                made(ty, T::Index(Box::new(base), Box::new(at)))
            }
            A::In(item, container) => {
                let container = self.value(scope, container)?;
                match container.ty.clone() {
                    Type::Str => {
                        let part = self.value(scope, item)?;
                        if part.ty != Type::Str {
                            return err(item.line, item.col, format!("only text can be in text, not {}", part.ty.a()));
                        }
                        made(Type::Bool, T::Runtime("rt_str_contains", vec![part, container], false))
                    }
                    Type::List(of) => {
                        let value = self.value_for(scope, item, Some(&of))?;
                        match self.fit(value, &of) {
                            Ok(value) => made(Type::Bool, T::In(Box::new(value), Box::new(container))),
                            Err(got) => {
                                let msg = format!("this list holds {}, so {} is never in it", self.resolve(&of).name(), got.a());
                                err(item.line, item.col, msg)
                            }
                        }
                    }
                    Type::Dict(key, _) => {
                        let key = self.key(scope, item, &key)?;
                        let kind = kind(&container.ty);
                        made(Type::Bool, T::Runtime("rt_dict_has", vec![container, key, kind], false))
                    }
                    other => err(line, col, format!("\"in\" looks inside a list, dict or text, not {}", other.a())),
                }
            }
            A::Method(base, name, args) => {
                if let Some(module) = module(scope, base) {
                    if module == "http" {
                        return self.web(scope, name, args, line, col);
                    }
                    return self.library(scope, module, name, args, line, col);
                }
                if let Some(asked) = self.asked(scope, base, name, line, col)? {
                    return self.ask(scope, asked, name, args, None, line, col);
                }
                self.method(scope, base, name, args, line, col)
            }
        }
    }

    fn field(&self, ty: &Type, field: &str, line: usize, col: usize) -> Result<(usize, Type)> {
        let ty = self.resolve(ty);
        let Some(fields) = self.fields(&ty) else {
            return err(line, col, format!("{} has no \"{field}\"", ty.a())).short(format!("{} has no {field}", ty.name()));
        };
        match fields.iter().position(|(f, _)| f == field) {
            Some(index) => Ok((index, fields[index].1.clone())),
            None => {
                let has: Vec<&str> = fields.iter().map(|(f, _)| f.as_str()).collect();
                let whole = if let Type::Record(name) = &ty { name } else { "this group" };
                let called = if let Type::Record(name) = &ty { name } else { "group" };
                match closest(field, has.iter().copied()) {
                    Some(meant) => err(line, col, format!("{whole} has no \"{field}\". Did you mean \"{meant}\"?"))
                        .short(format!("{called} has no {field} -> {meant}")),
                    None => err(line, col, format!("{whole} has no \"{field}\"; it has {}", has.join(", ")))
                        .short(format!("{called} has no {field}; has {}", has.join(","))),
                }
            }
        }
    }

    /// One of the values in a, b = pair, where `count` names get one.
    fn nth(&mut self, base: typed::Expr, at: usize, count: usize, line: usize, col: usize) -> Result<typed::Expr> {
        let made = |ty, kind| typed::Expr { ty, line, kind, proof: Proof::default() };
        let ty = self.resolve(&base.ty);
        if let Type::List(of) = &ty {
            let number = |n: usize| made(Type::Int, T::Int(n as i64));
            // The first one makes sure that there are as many as names.
            let place = match at {
                0 => {
                    // The parser put the list in a local.
                    let T::Local { slot, .. } = base.kind else { unreachable!("values come from a local") };
                    let len = made(Type::Int, T::Len(Box::new(local(ty.clone(), line, slot))));
                    made(Type::Int, T::Runtime("rt_unpack", vec![len, number(count)], true))
                }
                _ => number(at),
            };
            return Ok(made((**of).clone(), T::Index(Box::new(base), Box::new(place))));
        }
        if at > 0 && self.fields(&ty).is_none_or(|fields| fields.len() != count) {
            return already_reported();
        }
        let Some(fields) = self.fields(&ty) else {
            return err(line, col, format!("{count} names need a group or a list to take values from, not {}", ty.a()))
                .short(format!("{count} names, got {}", ty.name()));
        };
        if fields.len() != count {
            let values = if fields.len() == 1 { "value" } else { "values" };
            return err(line, col, format!("there are {count} names here, but the group has {} {values}", fields.len()))
                .short(format!("{count} names, {} {values}", fields.len()));
        }
        Ok(made(fields[at].1.clone(), T::Field(Box::new(base), at)))
    }

    /// Match what a call was given with what it needs.
    #[allow(clippy::too_many_arguments)]
    fn inputs(
        &mut self,
        scope: &mut Scope,
        name: &str,
        params: &[(String, Type)],
        defaults: &[Option<ast::Expr>],
        args: &[ast::Expr],
        line: usize,
        col: usize,
    ) -> Result<Vec<typed::Expr>> {
        let optional = defaults.iter().flatten().count();
        let mut given: Vec<Option<&ast::Expr>> = vec![None; params.len()];
        let mut by_name = false;
        for (i, arg) in args.iter().enumerate() {
            let A::Given(input, value) = &arg.kind else {
                if let Some(place) = given.get_mut(i) {
                    *place = Some(arg);
                }
                continue;
            };
            by_name = true;
            let Some(at) = params.iter().position(|(p, _)| p == input) else {
                let meant = closest(input, params.iter().map(|(p, _)| p.as_str()));
                let has: Vec<&str> = params.iter().map(|(p, _)| p.as_str()).collect();
                let rest = if meant.is_some() || has.is_empty() { did_you_mean(meant) } else { format!("; it has {}", has.join(", ")) };
                return err(arg.line, arg.col, format!("\"{name}\" has no input called \"{input}\"{rest}"))
                    .short(format!("{name} has no {input}; has {}", has.join(",")));
            };
            if given[at].is_some() {
                return err(arg.line, arg.col, format!("\"{input}\" is given twice")).short(format!("{input} twice"));
            }
            given[at] = Some(value);
        }
        let missing = |i: &usize| given[*i].is_none() && !defaults.get(*i).is_some_and(Option::is_some);
        let first_missing = (0..params.len()).find(missing);
        if let (Some(i), true) = (first_missing, by_name) {
            return err(line, col, format!("\"{name}\" also needs \"{}\"", params[i].0)).short(format!("{name} needs {}", params[i].0));
        }
        if args.len() > params.len() || first_missing.is_some() {
            let least = params.len() - optional;
            let between = if optional == 1 { "or" } else { "to" };
            let count = if optional > 0 { format!("{least} {between} {}", params.len()) } else { params.len().to_string() };
            let inputs = if count == "1" { "input" } else { "inputs" };
            return err(line, col, format!("\"{name}\" takes {count} {inputs}, not {}", args.len()))
                .short(format!("{name} takes {count} {inputs}, got {}", args.len()));
        }
        let mut values = Vec::new();
        for (i, (param, want)) in params.iter().enumerate() {
            let Some(arg) = given[i] else {
                values.push(self.default(defaults[i].as_ref().unwrap(), param, want)?);
                continue;
            };
            let value = self.value_for(scope, arg, Some(want))?;
            match self.fit(value, want) {
                Ok(value) => values.push(value),
                Err(got) => {
                    let hint = if got.is_number() && want.is_number() {
                        format!(" (convert with \"-> {}\")", want.name())
                    } else {
                        String::new()
                    };
                    let msg = format!("\"{name}\" needs {} for \"{param}\", not {}{hint}", want.a(), got.a());
                    return err(arg.line, arg.col, msg).short(format!("{name} {param} is {}, got {}", want.name(), got.name()));
                }
            }
        }
        Ok(values)
    }

    fn built_in(
        &mut self,
        scope: &mut Scope,
        name: &str,
        args: &[ast::Expr],
        by: Option<&str>,
        line: usize,
        col: usize,
    ) -> Result<typed::Expr> {
        let made = |ty, kind| Ok(typed::Expr { ty, line, kind, proof: Proof::default() });
        match name {
            "print" => return err(line, col, "\"print\" doesn't give back a value"),
            "range" => return err(line, col, "\"range\" only works in a loop: for i in range(10):"),
            "fail" | "exit" => return err(line, col, format!("\"{name}\" ends things, so put it on its own line")),
            _ => {}
        }
        if let Some(found) = crate::library::find("", name) {
            if by.is_some() {
                return err(line, col, "\"by=\" only works in max, min and sort");
            }
            return self.from_library(scope, name, &found, args, line, col);
        }
        let mut args = args.to_vec();
        let mut largest_first = false;
        if let (true, Some(A::Given(word, value))) = (name == "sort", args.last().map(|last| last.kind.clone())) {
            let last = args.pop().unwrap();
            match (word.as_str(), &value.kind) {
                ("reverse", A::Bool(on)) => largest_first = *on,
                ("reverse", _) => return err(last.line, last.col, "\"reverse\" is True or False here, and nothing else"),
                ("key", _) => return err(last.line, last.col, "use by=.field to say what to compare").short("key= -> by=.field"),
                _ => return err(last.line, last.col, format!("\"sort\" has \"by\" and \"reverse\", but no \"{word}\"")),
            }
        }
        let mut values = Vec::new();
        for arg in &args {
            no_name(arg)?;
            values.push(self.value(scope, arg)?);
        }
        if let (Some(_), "len" | "reverse" | "env" | "abs" | "round" | "sum" | "any" | "all") = (by, name) {
            return err(line, col, "\"by=\" only works in max, min and sort");
        }
        if matches!(name, "abs" | "round" | "sum" | "any" | "all") {
            return self.numbers(name, values, line, col);
        }
        let max = name == "max";
        if matches!(name, "max" | "min") && values.len() >= 2 && by.is_none() {
            if let Some(other) = values.iter().find(|value| !value.ty.is_number()) {
                let what = if values.len() == 2 { format!("{} and {}", values[0].ty.name(), values[1].ty.name()) } else { other.ty.a() };
                return err(line, col, format!("\"{name}\" needs numbers or a list, not {what}"));
            }
            let ty = if values.iter().all(|value| value.ty == Type::Int) { Type::Int } else { Type::Float };
            let picked = values.into_iter().map(|value| widen(value, &ty)).reduce(|a, b| {
                let kind = T::Pick { max, a: Box::new(a), b: Box::new(b) };
                typed::Expr { ty: ty.clone(), line, kind, proof: Proof::default() }
            });
            return Ok(picked.unwrap());
        }
        if let ("env", [value]) = (name, values.as_slice()) {
            if value.ty != Type::Str {
                return err(line, col, format!("\"env\" needs the name of a setting, not {}", value.ty.a()));
            }
            return made(Type::Str, T::Runtime("rt_env", values, false));
        }
        let [_] = values.as_slice() else {
            return err(line, col, format!("\"{name}\" takes 1 input, not {}", args.len()));
        };
        let value = values.pop().unwrap();
        if name == "reverse" && value.ty == Type::Str {
            return made(Type::Str, T::Runtime("rt_str_reverse", vec![value], false));
        }
        if name == "len" && value.ty == Type::Str {
            return made(Type::Int, T::Runtime("rt_str_len", vec![value], false));
        }
        if let ("len", Type::Dict(..)) = (name, &value.ty) {
            return made(Type::Int, T::Len(Box::new(value)));
        }
        let Type::List(of) = value.ty.clone() else {
            let what = if name == "len" { "a list, dict or text" } else { "a list" };
            return err(line, col, format!("\"{name}\" needs {what}, not {}", value.ty.a()));
        };
        let list = Box::new(value);
        if name == "len" {
            return made(Type::Int, T::Len(list));
        }
        if name == "reverse" {
            return made(list.ty.clone(), T::Rearrange(list, "rt_list_reverse"));
        }
        let (field, compared) = match by {
            Some(by) => {
                let (index, ty) = self.field(&of, by, line, col)?;
                (Some(index), ty)
            }
            None => (None, self.resolve(&of)),
        };
        match &compared {
            Type::Int | Type::Float | Type::Bool | Type::Str => {}
            group if by.is_none() && self.fields(group).is_some_and(|f| !f.is_empty()) => {
                return err(line, col, format!("say what to compare, like by=.{}", self.fields(group).unwrap()[0].0));
            }
            other => return err(line, col, format!("\"{name}\" can't compare {}", other.a())),
        }
        if name == "sort" {
            let ty = list.ty.clone();
            let turned = |list| Box::new(typed::Expr { ty: ty.clone(), line, kind: T::Rearrange(list, "rt_list_reverse"), proof: Proof::default() });
            if !largest_first {
                return made(ty, T::Sort(list, field));
            }
            // Turned round before as well, so that equal things keep their order.
            let list = if matches!((&compared, field), (Type::Float, _) | (_, Some(_))) { turned(list) } else { list };
            let sorted = typed::Expr { ty: ty.clone(), line, kind: T::Sort(list, field), proof: Proof::default() };
            return Ok(*turned(Box::new(sorted)));
        }
        made(*of, T::Best { list, field, by: if max { typed::Best::Largest } else { typed::Best::Smallest } })
    }

    /// http.get, http.post and http.request
    fn web(&mut self, scope: &mut Scope, name: &str, args: &[ast::Expr], line: usize, col: usize) -> Result<typed::Expr> {
        let param = |name: &str, ty: Type| (name.to_string(), ty);
        let (url, headers) = (param("url", Type::Str), param("headers", Type::list(Type::Str)));
        // The body can be anything, so it is looked at separately. Its place is noted here.
        let (function, params, body_at, returns) = match name {
            "get" => ("rt_http_get", vec![url, headers], None, Type::Str),
            "post" => ("rt_http_post", vec![url, headers], Some(1), Type::Str),
            "request" => {
                let answer = Type::Group(vec![param("status", Type::Int), param("body", Type::Str)]);
                ("rt_http_request", vec![param("method", Type::Str), url, headers], Some(3), answer)
            }
            "stop" => return self.web_stop(scope, args, line, col),
            _ => return self.library(scope, "http", name, args, line, col),
        };
        args.iter().try_for_each(no_name)?;
        let mut rest = args.to_vec();
        let body = body_at.filter(|at| *at < rest.len()).map(|at| rest.remove(at));
        if body_at.is_some() && body.is_none() {
            let inputs = if name == "post" { "a url and a body" } else { "a method, a url, headers and a body" };
            return err(line, col, format!("\"http.{name}\" takes {inputs}"));
        }
        // Headers can be left out.
        if name != "request" && rest.len() + 1 == params.len() {
            rest.push(ast::Expr { kind: A::List(Vec::new()), line, col });
        }
        let mut values = self.inputs(scope, &format!("http.{name}"), &params, &[], &rest, line, col)?;
        if let Some(body) = body {
            let value = self.value(scope, &body)?;
            let json = matches!(value.ty, Type::List(_) | Type::Dict(..) | Type::Record(_) | Type::Group(_));
            if !json && value.ty != Type::Str {
                return err(body.line, body.col, format!("a body is text, a group, a dict or a list, not {}", value.ty.a()));
            }
            let value = if json { typed::Expr { ty: Type::Str, line, kind: T::Convert(Box::new(value)), proof: Proof::default() } } else { value };
            values.insert(if name == "post" { 1 } else { 3 }, value);
            values.push(typed::Expr { ty: Type::Bool, line, kind: T::Bool(json), proof: Proof::default() });
        }
        Ok(typed::Expr { ty: returns, line, kind: T::Runtime(function, values, true), proof: Proof::default() })
    }

    /// http.stop(404, "no such thing"): answers the visitor and ends the page.
    fn web_stop(&mut self, scope: &mut Scope, args: &[ast::Expr], line: usize, col: usize) -> Result<typed::Expr> {
        args.iter().try_for_each(no_name)?;
        let made = |ty, kind| typed::Expr { ty, line, kind, proof: Proof::default() };
        let (status, body) = args.split_at(args.len().min(1));
        let mut values = self.inputs(scope, "http.stop", &[("status".into(), Type::Int)], &[], status, line, col)?;
        let (body, kind) = match body {
            [] => (made(Type::Str, T::Str(String::new())), 0),
            [body] => {
                let value = self.value(scope, body)?;
                match &value.ty {
                    Type::Str => (value, 0),
                    ty if *ty == html() => (made(Type::Str, T::Field(Box::new(value), 0)), 1),
                    Type::List(_) | Type::Dict(..) | Type::Record(_) | Type::Group(_) => (made(Type::Str, T::Convert(Box::new(value))), 2),
                    ty => {
                        let msg = format!("\"http.stop\" says a text, h\"...\" or a group, not {}", ty.a());
                        return err(body.line, body.col, msg).short(format!("http.stop: {} -> str", ty.name()));
                    }
                }
            }
            [_, more, ..] => return err(more.line, more.col, "\"http.stop\" takes a status and what to say"),
        };
        values.extend([body, made(Type::Int, T::Int(kind))]);
        Ok(made(Type::Nothing, T::Runtime("rt_web_stop", values, true)))
    }

    /// A value in f"..." or h"...".
    fn shown(&mut self, scope: &mut Scope, part: &ast::Expr, look: &typed::Look) -> Result<typed::Expr> {
        let value = self.value(scope, part)?;
        let for_numbers = look.zeros || look.commas || look.decimals.is_some();
        if for_numbers && !value.ty.is_number() {
            return err(part.line, part.col, format!("only a number can be shown this way, not {}", value.ty.a()))
                .short(format!("number format on {}", value.ty.name()));
        }
        Ok(if look.decimals.is_some() { widen(value, &Type::Float) } else { value })
    }

    /// h"<p>{name}</p>": every value is made safe for the place it goes to.
    fn html(&mut self, scope: &mut Scope, parts: &[(ast::Expr, ast::Look)], line: usize, col: usize) -> Result<typed::Expr> {
        let made = |ty, kind| typed::Expr { ty, line, kind, proof: Proof::default() };
        let mut reader = crate::html::Reader::new();
        let mut values = Vec::new();
        for (part, look) in parts {
            if let A::Str(text) = &part.kind {
                reader.text(text);
                values.push((made(Type::Str, T::Str(text.clone())), typed::Look::default()));
                continue;
            }
            let (value, look) = (self.shown(scope, part, look)?, look.clone());
            let place = reader.place();
            reader.value();
            let is_plain = look == typed::Look::default();
            let is_safe = value.ty.is_number() || value.ty == Type::Bool || is_fixed(part) && matches!(place, Place::Number(_));
            if is_safe {
                values.push((as_text(value), look));
                continue;
            }
            if let Place::Number(why) = place {
                return err(part.line, part.col, format!("this is not a safe place for a value: {why}")).short(format!("unsafe place in h\"...\": {why}"));
            }
            if value.ty == html() || value.ty == Type::list(html()) {
                if place != Place::Open {
                    let msg = "a piece of a page can only go between tags; put a text here";
                    return err(part.line, part.col, msg).short("html goes between tags; use str here");
                }
                if !is_plain {
                    return err(part.line, part.col, "a piece of a page is shown as it is; leave out what follows \":\"").short("no format on html");
                }
                let text = if value.ty == html() { T::Field(Box::new(value), 0) } else { T::Runtime("rt_html_join", vec![value], false) };
                values.push((made(Type::Str, text), look));
                continue;
            }
            let function = if place == Place::Link { "rt_html_link" } else { "rt_html_safe" };
            let text = if value.ty == Type::Str && is_plain { value } else { made(Type::Str, T::Mixed(vec![(value, look)])) };
            values.push((made(Type::Str, T::Runtime(function, vec![text], false)), typed::Look::default()));
        }
        if let Some(what) = reader.unfinished() {
            return err(line, col, format!("{what}; keep a whole tag in one h\"...\"")).short(what);
        }
        Ok(made(html(), T::Record(vec![made(Type::Str, T::Mixed(values))])))
    }

    fn method(
        &mut self,
        scope: &mut Scope,
        base: &ast::Expr,
        name: &str,
        args: &[ast::Expr],
        line: usize,
        col: usize,
    ) -> Result<typed::Expr> {
        let made = |ty, kind| Ok(typed::Expr { ty, line, kind, proof: Proof::default() });
        let better = match name {
            "append" | "push" => Some("add"),
            "strip" => Some("trim"),
            "startswith" => Some("starts_with"),
            "endswith" => Some("ends_with"),
            "lstrip" | "rstrip" => Some("trim"),
            "splitlines" => Some("lines"),
            "isdigit" | "isnumeric" | "isdecimal" => Some("is_digit"),
            "isalpha" => Some("is_letter"),
            "isspace" => Some("is_space"),
            "toUpperCase" => Some("upper"),
            "toLowerCase" => Some("lower"),
            _ => None,
        };
        if let Some(better) = better {
            return err(line, col, format!("use \"{better}\" instead of \"{name}\"")).short(format!("{name} -> {better}"));
        }
        let list = if let A::Name(list) = &base.kind { list.as_str() } else { "xs" };
        match name {
            "len" | "length" | "size" | "count" if args.is_empty() => {
                return err(line, col, "use len(...) to count").short(format!("{name} -> len({list})"));
            }
            "sort" | "sorted" | "reverse" | "reversed" => {
                let new = if name.starts_with("sort") { "sort" } else { "reverse" };
                let fix = format!("{list} = {new}({list})");
                return err(line, col, format!("write \"{fix}\"")).short(format!(".{name} -> {fix}"));
            }
            "contains" | "includes" | "has" => {
                return err(line, col, "write \"x in items\"").short(format!(".{name} -> x in {list}"));
            }
            "index" => return err(line, col, "use \"find\", which gives -1 if it is not there").short("index -> find"),
            "extend" | "update" => {
                return err(line, col, format!("write \"{list} += more\" to add another list")).short(format!(".{name} -> {list} += more"));
            }
            "clear" => return err(line, col, format!("write \"{list} = []\"")).short(format!(".clear -> {list} = []")),
            "remove" | "delete" => {
                let msg = format!("use \"pop\", which takes out what is at a position or key: {list}.pop(0)");
                return err(line, col, msg).short(format!(".{name} -> {list}.pop(...)"));
            }
            "items" if args.is_empty() => {
                let msg = format!("leave out \"items()\"; two names give the key and the value: for key, value in {list}");
                return err(line, col, msg).short(format!("no items(); for k, v in {list}"));
            }
            "zfill" => return err(line, col, "write it like f\"{n:05}\"").short(".zfill(5) -> f\"{n:05}\""),
            "copy" if args.is_empty() => {
                return err(line, col, "leave out \"copy()\"; b = a already gives b a value of its own").short("drop .copy()");
            }
            "format" => return err(line, col, "put values inside text like f\"Hi {name}\"").short(".format -> f\"{x}\""),
            _ => {}
        }
        if matches!(name, "add" | "insert") {
            return err(line, col, format!("\"{name}\" doesn't give back a value; put it on its own line"));
        }
        args.iter().try_for_each(no_name)?;
        if name == "pop" {
            let list = self.place(scope, base)?;
            return match (list.ty.clone(), args) {
                (Type::List(of), []) => made(*of, T::Pop(Box::new(list), None)),
                (Type::List(of), [at]) => {
                    let value = self.value(scope, at)?;
                    if value.ty != Type::Int {
                        return err(at.line, at.col, format!("\"pop\" takes a position, which is an int, not {}", value.ty.a()));
                    }
                    made(*of, T::Pop(Box::new(list), Some(Box::new(value))))
                }
                (Type::Dict(key, value), [at]) => {
                    let at = self.key(scope, at, &key)?;
                    made(*value, T::Pop(Box::new(list), Some(Box::new(at))))
                }
                (Type::Dict(key, _), []) => err(line, col, format!("say which {} to take out, like .pop(key)", key.name())),
                (Type::List(_) | Type::Dict(..), _) => err(line, col, format!("\"pop\" takes at most 1 input, not {}", args.len())),
                (other, _) => err(line, col, format!("{} has no \"pop\"", other.a())),
            };
        }
        let base = self.value(scope, base)?;
        if let Type::Dict(key, value) = base.ty.clone() {
            return self.dict_method(scope, base, (*key, *value), name, args, line, col);
        }
        if let ("find" | "count", Type::List(of), [item]) = (name, base.ty.clone(), args) {
            let value = self.value_for(scope, item, Some(&of))?;
            let value = self.fit(value, &of).or_else(|got| {
                err(item.line, item.col, format!("this list holds {}, so {} is never in it", self.resolve(&of).name(), got.a()))
            })?;
            let function = if name == "find" { "rt_list_find" } else { "rt_list_count" };
            let kind = kind(&of);
            return made(Type::Int, T::Runtime(function, vec![base, value, kind], false));
        }
        let texts = Type::list(Type::Str);
        // How many texts it takes, what it gives back, the runtime function, and whether it can fail.
        let (count, returns, function, line_needed) = match (&base.ty, name) {
            (Type::Str, "upper") => (0, Type::Str, "rt_str_upper", false),
            (Type::Str, "lower") => (0, Type::Str, "rt_str_lower", false),
            (Type::Str, "trim") => (0, Type::Str, "rt_str_trim", false),
            (Type::Str, "visible") => (0, Type::Str, "rt_str_visible", false),
            (Type::Str, "lines") => (0, texts, "rt_str_lines", false),
            (Type::Str, "is_digit") => (0, Type::Bool, "rt_str_is_digit", false),
            (Type::Str, "is_letter") => (0, Type::Bool, "rt_str_is_letter", false),
            (Type::Str, "is_space") => (0, Type::Bool, "rt_str_is_space", false),
            (Type::Str, "split") if args.is_empty() => (0, texts, "rt_str_words", false),
            (Type::Str, "split") => (1, texts, "rt_str_split", true),
            (Type::Str, "replace") => (2, Type::Str, "rt_str_replace", false),
            (Type::Str, "starts_with") => (1, Type::Bool, "rt_str_starts_with", false),
            (Type::Str, "ends_with") => (1, Type::Bool, "rt_str_ends_with", false),
            (Type::Str, "find") => (1, Type::Int, "rt_str_find", false),
            (Type::Str, "count") => (1, Type::Int, "rt_str_count", false),
            (Type::List(of), "join") if **of == Type::Str => (1, Type::Str, "rt_list_join", false),
            (ty, _) if self.talks_with(ty).is_some() => {
                return err(line, col, format!("a conversation has no \"{name}\"; go on with {list}.ask(\"...\")")).short(format!("{list}.{name} -> {list}.ask"));
            }
            (ty, _) => {
                let has: &[&str] = match ty {
                    Type::Str => &[
                        "upper", "lower", "trim", "split", "lines", "replace", "starts_with", "ends_with", "find", "count", "is_digit", "is_letter",
                        "is_space", "visible",
                    ],
                    Type::List(_) => &["add", "insert", "pop", "join", "find", "count"],
                    _ => &[],
                };
                let meant = closest(name, has.iter().copied());
                let short = meant.map_or(format!("{} has no {name}", ty.name()), |m| format!("{} has no {name} -> {m}", ty.name()));
                return err(line, col, format!("{} has no \"{name}\"{}", ty.a(), did_you_mean(meant))).short(short);
            }
        };
        if args.len() != count {
            let inputs = if count == 1 { "input" } else { "inputs" };
            return err(line, col, format!("\"{name}\" takes {count} {inputs}, not {}", args.len()));
        }
        let mut parts = vec![base];
        for arg in args {
            let value = self.value(scope, arg)?;
            if value.ty != Type::Str {
                return err(arg.line, arg.col, format!("\"{name}\" needs text, not {}", value.ty.a()));
            }
            parts.push(value);
        }
        made(returns, T::Runtime(function, parts, line_needed))
    }
}

/// What only newer forms need.
impl Checker<'_> {
    fn unknown(&mut self, line: usize, col: usize, is_dict: bool) -> Type {
        self.unknowns.push((None, line, col, is_dict));
        Type::Unknown(self.unknowns.len() - 1)
    }

    /// Values that have to be of one kind. Gives that kind, and the values as it.
    fn same_kind(&mut self, values: Vec<typed::Expr>, exprs: &[&ast::Expr], rule: &str) -> Result<(Type, Vec<typed::Expr>)> {
        let mut of = values[0].ty.clone();
        for (value, item) in values.iter().zip(exprs).skip(1) {
            if self.unify(&of, &value.ty) {
                continue;
            }
            if let Some(both) = self.agree(&of, &value.ty) {
                of = both;
                continue;
            }
            if !(of.is_number() && value.ty.is_number()) {
                let (a, b) = (self.resolve(&of).name(), self.resolve(&value.ty).name());
                return err(item.line, item.col, format!("{rule}, not {a} and {b}"));
            }
            of = Type::Float;
        }
        let of = self.resolve(&of);
        let values = values.into_iter().map(|v| typed::Expr { ty: of.clone(), ..widen(v, &of) }).collect();
        Ok((of, values))
    }

    /// What a dict is looked up by.
    fn key(&mut self, scope: &mut Scope, key: &ast::Expr, want: &Type) -> Result<typed::Expr> {
        let value = self.value(scope, key)?;
        let known = matches!(value.ty, Type::Int | Type::Str);
        if !known || !self.unify(want, &value.ty) {
            let want = self.resolve(want);
            let want = if let Type::Unknown(_) = want { "an int or a str".into() } else { want.a() };
            return err(key.line, key.col, format!("this dict is looked up by {want}, not {}", value.ty.a()))
                .short(format!("key is {want}, got {}", value.ty.name()));
        }
        Ok(value)
    }

    #[allow(clippy::too_many_arguments)]
    fn dict_method(
        &mut self,
        scope: &mut Scope,
        dict: typed::Expr,
        (key_type, value_type): (Type, Type),
        name: &str,
        args: &[ast::Expr],
        line: usize,
        col: usize,
    ) -> Result<typed::Expr> {
        let made = |ty, kind| Ok(typed::Expr { ty, line, kind, proof: Proof::default() });
        let of = kind(&dict.ty);
        match (name, args) {
            ("keys", []) => made(Type::list(key_type), T::Runtime("rt_dict_keys", vec![dict, of], false)),
            ("values", []) => made(Type::list(value_type), T::Runtime("rt_dict_values", vec![dict, of], false)),
            ("get", [key, other]) => {
                let key = self.key(scope, key, &key_type)?;
                let value = self.value_for(scope, other, Some(&value_type))?;
                let value = self.fit(value, &value_type).or_else(|got| {
                    let holds = self.resolve(&value_type).name();
                    err(other.line, other.col, format!("this dict holds {holds}, so \"get\" can't fall back on {}", got.a()))
                        .short(format!("get falls back on {holds}, got {}", got.name()))
                })?;
                made(self.resolve(&value_type), T::Get(Box::new(dict), Box::new(key), Box::new(value)))
            }
            ("get", [_]) => err(line, col, "say what \"get\" gives back if the key is not there, like .get(key, 0)").short(".get(key, default)"),
            ("get", _) => err(line, col, format!("\"get\" takes a key and what to give back if it is not there, not {} inputs", args.len())),
            ("keys" | "values", _) => err(line, col, format!("\"{name}\" takes no inputs")),
            _ => {
                let meant = closest(name, ["get", "keys", "values", "pop"]);
                let rest = if meant.is_some() { did_you_mean(meant) } else { "; it has get, keys, values and pop".into() };
                err(line, col, format!("a dict has no \"{name}\"{rest}")).short(unknown("dict.", name, meant))
            }
        }
    }

    /// a if cond else b
    fn choose(
        &mut self,
        scope: &mut Scope,
        cond: &ast::Expr,
        [a, b]: [&ast::Expr; 2],
        want: Option<&Type>,
        line: usize,
        _col: usize,
    ) -> Result<typed::Expr> {
        let cond = self.condition(scope, "if", cond)?;
        let values = vec![self.value_for(scope, a, want)?, self.value_for(scope, b, want)?];
        let (ty, mut values) = self.same_kind(values, &[a, b], "both sides of \"else\" have to be one kind of thing")?;
        let b = values.pop().unwrap();
        let parts = (Box::new(cond), Box::new(values.pop().unwrap()), Box::new(b));
        Ok(typed::Expr { ty, line, kind: T::Choose(parts.0, parts.1, parts.2), proof: Proof::default() })
    }

    /// [item for x in items if cond] becomes a function that makes the list in
    /// a loop. It is given the variables that are used inside.
    fn each(&mut self, scope: &mut Scope, each: &ast::Each, want: Option<&Type>, line: usize, col: usize) -> Result<typed::Expr> {
        for ast::Named { name, line, col } in &each.names {
            if scope.names.contains_key(name) {
                return err(*line, *col, format!("\"{name}\" is already in use; give this loop another name"));
            }
        }
        let mut used = Vec::new();
        names_in_each(each, &mut |name| used.push(name.clone()));
        let (mut params, mut args): (Vec<(String, Type)>, Vec<typed::Expr>) = (Vec::new(), Vec::new());
        for name in used {
            let A::Name(called) = &name.kind else { continue };
            if params.iter().any(|(p, _)| p == called) || !scope.names.contains_key(called) && !scope.broken.contains(called) {
                continue;
            }
            let value = self.value(scope, &name)?;
            params.push((called.clone(), value.ty.clone()));
            args.push(value);
        }
        let expr = |kind| ast::Expr { kind, line, col };
        let stmt = |kind| ast::Stmt { kind, line, col };
        // No variable in the source can have this name.
        let made = || expr(A::Name(".made".into()));
        let (empty, put) = match &each.key {
            Some(key) => {
                let place = expr(A::Index(Box::new(made()), Box::new(key.clone())));
                (expr(A::Dict(Vec::new())), S::Set(place, each.item.clone()))
            }
            None => {
                let add = A::Method(Box::new(made()), "add".into(), vec![each.item.clone()]);
                (expr(A::List(Vec::new())), S::Expr(ast::Expr { kind: add, line: each.item.line, col: each.item.col }))
            }
        };
        let mut put = ast::Stmt { kind: put, line: each.item.line, col: each.item.col };
        if let Some(only) = &each.only {
            put = stmt(S::If(only.clone(), vec![put], Vec::new()));
        }
        let want = want.filter(|ty| unknown_in(ty).is_none() && matches!((ty, &each.key), (Type::List(_), None) | (Type::Dict(..), Some(_))));
        let start = match want {
            Some(want) => S::Declare(".made".into(), want.clone(), Some(empty)),
            None => S::Assign(".made".into(), empty),
        };
        let body = vec![stmt(start), stmt(S::For(each.names.clone(), each.over.clone(), vec![put])), stmt(S::Return(Some(made())))];
        let name = format!(".each{}", self.funcs.len());
        let index = self.add_func(Rc::new(ast::Func { name, params, body, line, col, ..Default::default() }));
        if self.failed[index] {
            return already_reported();
        }
        let ty = self.returns[index].clone().unwrap();
        Ok(typed::Expr { ty, line, kind: T::Call(index, args), proof: Proof::default() })
    }

    /// What the values of a group are if they are left out.
    fn defaults_of(&self, ty: &Type) -> Vec<Option<ast::Expr>> {
        let Type::Record(name) = ty else { return Vec::new() };
        if self.talks_with(ty).is_some() {
            let start = |kind| Some(ast::Expr { kind, line: 0, col: 0 });
            return vec![start(A::Str(String::new())), start(A::Int(0))];
        }
        self.source.records.iter().find(|r| r.name == *name).map_or(Vec::new(), |r| r.defaults.clone())
    }

    fn default(&mut self, value: &ast::Expr, name: &str, want: &Type) -> Result<typed::Expr> {
        // A plain value, so there is nothing around it that it could use.
        let mut is_variable = false;
        names_in(value, &mut |e| is_variable |= matches!(&e.kind, A::Name(name) if self.top_level_names.contains(name)));
        let place = (value.line, value.col);
        if self.defaults.contains(&place) {
            return err(value.line, value.col, format!("what \"{name}\" falls back on is made with itself, so it would never end"))
                .short(format!("default of {name} needs itself"));
        }
        self.defaults.push(place);
        let typed = if is_variable { Ok(None) } else { self.value_for(&mut Scope::new(None), value, Some(want)).map(Some) };
        self.defaults.pop();
        let typed = typed?;
        let Some(typed) = typed.filter(is_written_out) else {
            let msg = format!("what \"{name}\" falls back on has to be a plain value, like 0, \"\" or []");
            return err(value.line, value.col, msg).short(format!("default of {name}: plain value only"));
        };
        self.given(name, typed, want, value.line, value.col)
    }

    /// What inputs are if they are left out, as JSON.
    fn default_texts(&mut self, params: &[(String, Type)], defaults: &[Option<ast::Expr>]) -> Result<Vec<Option<String>>> {
        let mut out = Vec::new();
        for ((name, ty), default) in params.iter().zip(defaults) {
            out.push(match default {
                Some(value) => {
                    let value = self.default(value, name, ty)?;
                    Some(self.json(&value))
                }
                None => None,
            });
        }
        Ok(out)
    }

    fn record_defaults(&mut self) -> HashMap<String, Vec<Option<String>>> {
        let source = self.source;
        let mut out: HashMap<_, _> = source.agents.iter().map(|a| (a.name.clone(), vec![Some("\"\"".to_string()), Some("0".to_string())])).collect();
        out.insert("html".into(), vec![None]);
        for r in &source.records {
            let texts = self.default_texts(&r.fields, &r.defaults);
            if let Some(texts) = self.note(texts) {
                out.insert(r.name.clone(), texts);
            }
        }
        out
    }

    /// A plain value as JSON.
    fn json(&self, value: &typed::Expr) -> String {
        let text = |text: &str| {
            let mut out = String::from("\"");
            for c in text.chars() {
                match c {
                    '"' | '\\' => out.extend(['\\', c]),
                    c if c < ' ' => out += &format!("\\u{:04x}", c as u32),
                    c => out.push(c),
                }
            }
            out + "\""
        };
        match &value.kind {
            T::Int(n) => n.to_string(),
            T::Float(n) => format!("{n:?}"),
            T::Bool(b) => b.to_string(),
            T::Str(s) => text(s),
            T::Neg(a) => format!("-{}", self.json(a)),
            T::Convert(a) => self.json(a),
            T::List(items) => format!("[{}]", items.iter().map(|i| self.json(i)).collect::<Vec<_>>().join(", ")),
            T::Dict(items) => {
                let pairs = items.chunks(2).map(|pair| {
                    let key = self.json(&pair[0]);
                    let key = if key.starts_with('"') { key } else { format!("\"{key}\"") };
                    format!("{key}: {}", self.json(&pair[1]))
                });
                format!("{{{}}}", pairs.collect::<Vec<_>>().join(", "))
            }
            T::Record(items) => {
                let fields = self.fields(&value.ty).unwrap();
                let pairs = fields.iter().zip(items).map(|((name, _), item)| format!("{}: {}", text(name), self.json(item)));
                format!("{{{}}}", pairs.collect::<Vec<_>>().join(", "))
            }
            _ => unreachable!("the parser allows only plain values here"),
        }
    }

    // ---- the functions that come with the language

    fn not_in_library<T>(&self, module: &str, name: &str, line: usize, col: usize) -> Result<T> {
        let has = crate::library::names(module);
        let meant = closest(name, has.iter().copied());
        let rest = if meant.is_some() { did_you_mean(meant) } else { format!("; it has {}", has.join(", ")) };
        err(line, col, format!("{module} has no \"{name}\"{rest}")).short(unknown(&format!("{module}."), name, meant))
    }

    fn library(&mut self, scope: &mut Scope, module: &str, name: &str, args: &[ast::Expr], line: usize, col: usize) -> Result<typed::Expr> {
        if let ("random", "pick" | "shuffle", [list]) = (module, name, args) {
            no_name(list)?;
            let value = self.value(scope, list)?;
            let Type::List(of) = value.ty.clone() else {
                return err(list.line, list.col, format!("\"random.{name}\" needs a list, not {}", value.ty.a()));
            };
            let (ty, kind) = if name == "pick" {
                (*of, T::Best { list: Box::new(value), field: None, by: typed::Best::Random })
            } else {
                (value.ty.clone(), T::Rearrange(Box::new(value), "rt_list_shuffle"))
            };
            return Ok(typed::Expr { ty, line, kind, proof: Proof::default() });
        }
        let Some(found) = crate::library::find(module, name) else {
            if crate::library::constant(module, name).is_some() {
                return err(line, col, format!("leave out the brackets: {module}.{name}"));
            }
            return self.not_in_library(module, name, line, col);
        };
        self.from_library(scope, &format!("{module}.{name}"), &found, args, line, col)
    }

    fn from_library(
        &mut self,
        scope: &mut Scope,
        name: &str,
        found: &crate::library::Function,
        args: &[ast::Expr],
        line: usize,
        col: usize,
    ) -> Result<typed::Expr> {
        // A library asks a person only when there is one: see approval.ri.
        if name == "input" && self.source.libraries.get(line >> crate::files::FILE) != Some(&true) {
            self.asks.get_or_insert((line, col));
        }
        let other = |default: &Option<A>| default.clone().map(|kind| ast::Expr { kind, line, col });
        let defaults: Vec<Option<ast::Expr>> = found.defaults.iter().map(other).collect();
        let values = self.inputs(scope, name, &found.params, &defaults, args, line, col)?;
        Ok(typed::Expr { ty: found.returns.clone(), line, kind: T::Runtime(found.runtime, values, found.can_fail), proof: Proof::default() })
    }

    /// abs, round, sum, any and all
    fn numbers(&mut self, name: &str, mut values: Vec<typed::Expr>, line: usize, col: usize) -> Result<typed::Expr> {
        let made = |ty, function, values| Ok(typed::Expr { ty, line, kind: T::Runtime(function, values, true), proof: Proof::default() });
        if let ("round", [x, places]) = (name, values.as_slice()) {
            if !x.ty.is_number() || places.ty != Type::Int {
                let msg = format!("\"round\" takes a number and how many digits to keep, not {} and {}", x.ty.name(), places.ty.name());
                return err(line, col, msg);
            }
            let places = values.pop().unwrap();
            let x = widen(values.pop().unwrap(), &Type::Float);
            return made(Type::Float, "rt_round_to", vec![x, places]);
        }
        let [value] = values.as_slice() else {
            return err(line, col, format!("\"{name}\" takes 1 input, not {}", values.len()));
        };
        let of = if let Type::List(of) = &value.ty { (**of).clone() } else { Type::Nothing };
        match (name, &value.ty, &of) {
            ("abs", Type::Int, _) => made(Type::Int, "rt_int_abs", values),
            ("abs", Type::Float, _) => made(Type::Float, "rt_float_abs", values),
            ("round", Type::Int, _) => Ok(values.pop().unwrap()),
            ("round", Type::Float, _) => made(Type::Int, "rt_round", values),
            ("sum", _, Type::Int) => made(Type::Int, "rt_sum_int", values),
            ("sum", _, Type::Float) => made(Type::Float, "rt_sum_float", values),
            ("any", _, Type::Bool) => made(Type::Bool, "rt_any", values),
            ("all", _, Type::Bool) => made(Type::Bool, "rt_all", values),
            _ => {
                let needs = match name {
                    "abs" | "round" => "a number",
                    "sum" => "a list of numbers",
                    _ => "a list of True and False",
                };
                err(line, col, format!("\"{name}\" needs {needs}, not {}", value.ty.a())).short(format!("{name} needs {needs}, got {}", value.ty.name()))
            }
        }
    }
}

/// The description of a type, for a runtime function that needs it.
fn kind(ty: &Type) -> typed::Expr {
    typed::Expr { ty: Type::Int, line: 0, kind: T::Kind(ty.clone()), proof: Proof::default() }
}

/// What to write instead of a function that other languages have.
fn elsewhere(name: &str) -> Option<(String, String)> {
    let same = |new: &str| Some((format!("use \"{new}\" instead of \"{name}\""), format!("{name} -> {new}")));
    let (msg, short) = match name {
        "sorted" => return same("sort"),
        "reversed" => return same("reverse"),
        "printf" | "println" | "echo" | "puts" => return same("print"),
        "quit" => return same("exit"),
        "sleep" => return same("time.sleep"),
        "randint" => return same("random.int"),
        "sqrt" | "floor" | "ceil" | "sin" | "cos" | "tan" | "atan2" | "log" | "log2" | "log10" | "exp" => return same(&format!("math.{name}")),
        "enumerate" => ("two names in a loop give the position too: for i, x in items", "enumerate -> for i, x in items"),
        "zip" => ("go through one with positions: for i, x in xs, and use ys[i] for the other", "zip -> for i, x in xs; ys[i]"),
        "type" | "isinstance" => ("the type of each value is known before the program runs, so there is nothing to ask", "types are fixed; drop it"),
        "list" => ("make a list like [x for x in items]", "list(...) -> [x for x in ...]"),
        "set" => ("there are no sets; use a dict, like {x: True for x in items}", "set -> {x: True for x in items}"),
        "dict" => ("write a dict like {} or {\"a\": 1}", "dict(...) -> {...}"),
        "tuple" => ("there are no tuples; use a group, like (x = 1, y = 2)", "tuple -> (x = 1, y = 2)"),
        "map" => ("write [f(x) for x in items] instead of \"map\"", "map -> [f(x) for x in items]"),
        "filter" => ("write [x for x in items if ...] instead of \"filter\"", "filter -> [x for x in items if ...]"),
        "open" => ("use file.read(path) and file.write(path, text)", "open -> file.read(path), file.write(path, text)"),
        "bool" => ("compare the value instead, like x != 0", "bool(x) -> x != 0"),
        "pow" => ("write a ** b", "pow(a, b) -> a ** b"),
        "divmod" => ("use // and %", "divmod -> // and %"),
        "repr" => ("to turn a value into text, write (x -> str)", "repr(x) -> (x -> str)"),
        _ => return None,
    };
    Some((msg.into(), short.into()))
}

/// An input that is only told apart by its place.
fn no_name(arg: &ast::Expr) -> Result<()> {
    if let A::Given(name, _) = &arg.kind {
        return err(arg.line, arg.col, format!("this input has no name, so leave out \"{name} =\"")).short(format!("drop {name} ="));
    }
    Ok(())
}

/// The set of functions this names, like "math", unless a variable has the same name.
fn module<'e>(scope: &Scope, base: &'e ast::Expr) -> Option<&'e str> {
    let A::Name(name) = &base.kind else { return None };
    (crate::library::MODULES.contains(&name.as_str()) && !scope.names.contains_key(name)).then_some(name)
}

/// Every use of a name in an expression, leaving out the names that belong to
/// a loop inside it.
pub fn names_in(expr: &ast::Expr, found: &mut dyn FnMut(&ast::Expr)) {
    match &expr.kind {
        A::Name(_) => found(expr),
        A::Each(each) => names_in_each(each, found),
        _ => expr.parts().into_iter().for_each(|part| names_in(part, found)),
    }
}

fn names_in_each(each: &ast::Each, found: &mut dyn FnMut(&ast::Expr)) {
    names_in(&each.over, found);
    let own = |e: &ast::Expr| matches!(&e.kind, A::Name(name) if each.names.iter().any(|n| n.name == *name));
    for part in [each.key.as_ref(), Some(&each.item), each.only.as_ref()].into_iter().flatten() {
        names_in(part, &mut |e| if !own(e) { found(e) });
    }
}
