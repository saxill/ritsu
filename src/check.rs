use std::collections::{HashMap, HashSet};

use crate::ast::{self, BinOp, ExprKind as A, StmtKind as S, Type};
use crate::error::{Error, Result, Short, already_reported, closest, err};
use crate::typed::{self, ExprKind as T, Proof, StmtKind as TS};

const BUILT_IN: &[&str] = &["print", "len", "max", "min", "sort", "reverse", "range", "env"];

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
    /// The variables that "for" loops give each item to.
    loop_slots: HashSet<usize>,
    ended_loops: HashSet<String>,
    /// Names that a line with a mistake would have made. Using them is not another mistake.
    broken: HashSet<String>,
    slot_names: Vec<String>,
}

struct Checker<'a> {
    source: &'a ast::Program,
    by_name: HashMap<&'a str, usize>,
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
    /// What each unknown type turned out to be, and where it came from.
    unknowns: Vec<(Option<Type>, usize, usize)>,
}

pub fn check(source: &ast::Program) -> std::result::Result<typed::Program, Vec<Error>> {
    let mut checker = Checker::new(source).map_err(|e| vec![e])?;
    checker.check_tools();
    for i in 0..source.funcs.len() {
        if !checker.started[i] {
            checker.func(i);
        }
    }
    let mut scope = Scope::new(None);
    let before = checker.errors.len();
    let mut body = checker.block(&mut scope, &source.main);
    if checker.errors.len() == before {
        if let Err(e) = checker.finish(&mut body, &mut scope.locals) {
            checker.errors.push(e);
        }
    }
    if !checker.errors.is_empty() {
        checker.errors.sort_by_key(|e| (e.line, e.col));
        return Err(checker.errors);
    }
    let main = typed::Func { name: "main".into(), locals: scope.locals, names: scope.slot_names, body, ..Default::default() };
    let mut funcs: Vec<typed::Func> = checker.done.into_iter().map(Option::unwrap).collect();
    let tools = checker.tools.iter().map(|index| tool(source, &mut funcs, *index)).collect();
    Ok(typed::Program { records: checker.records, funcs, tools, agents: checker.agents, serves: checker.serves, main })
}

/// Describe a tool, and add the function that an AI model uses it through: it
/// takes one group with all the inputs, and gives back text.
fn tool(source: &ast::Program, funcs: &mut Vec<typed::Func>, index: usize) -> typed::Tool {
    let made = |ty, kind| typed::Expr { ty, line: 0, kind, proof: Proof::default() };
    let f = &source.funcs[index];
    let input = Type::Group(f.params.clone());
    let part = |(i, (_, ty)): (usize, &(String, Type))| made(ty.clone(), T::Field(Box::new(local(input.clone(), 0, 0)), i));
    let call = T::Call(index, f.params.iter().enumerate().map(part).collect());
    let body = match funcs[index].returns.clone() {
        None => {
            let done = made(Type::Str, T::Str("done".into()));
            vec![TS::Expr(made(Type::Nothing, call)), TS::Return(Some(done))]
        }
        Some(Type::Str) => vec![TS::Return(Some(made(Type::Str, call)))],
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
    typed::Tool { name: f.name.clone(), about: f.about.clone(), input, run: funcs.len() - 1 }
}

impl<'a> Checker<'a> {
    fn new(source: &'a ast::Program) -> Result<Checker<'a>> {
        let records = records(source)?;
        let mut by_name = HashMap::new();
        for (i, f) in source.funcs.iter().enumerate() {
            if BUILT_IN.contains(&f.name.as_str()) {
                return err(f.line, f.col, format!("\"{}\" is built in; give this function another name", f.name));
            }
            if by_name.insert(f.name.as_str(), i).is_some() || records.contains_key(&f.name) {
                return err(f.line, f.col, format!("there are two things called \"{}\"", f.name));
            }
        }
        let mut names = HashSet::new();
        for a in &source.agents {
            if BUILT_IN.contains(&a.name.as_str()) || a.name == "http" {
                return err(a.line, a.col, format!("\"{}\" is built in; give this agent another name", a.name));
            }
            if !names.insert(&a.name) || by_name.contains_key(a.name.as_str()) || records.contains_key(&a.name) {
                return err(a.line, a.col, format!("there are two things called \"{}\"", a.name));
            }
        }
        let mut top_level_names = HashSet::new();
        assigned_names(&source.main, &mut top_level_names);
        let count = source.funcs.len();
        Ok(Checker {
            source,
            by_name,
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
            unknowns: Vec::new(),
        })
    }
}

/// Check the types made with "group" and every use of their names.
fn records(source: &ast::Program) -> Result<typed::Records> {
    let mut records = typed::Records::new();
    for r in &source.records {
        if matches!(r.name.as_str(), "int" | "float" | "bool" | "str" | "list") || BUILT_IN.contains(&r.name.as_str()) {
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
    for (name, line, col) in &source.named_types {
        if !records.contains_key(name) {
            let known = records.keys().map(String::as_str).chain(["int", "float", "bool", "str", "list"]);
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

fn did_you_mean(meant: Option<&str>) -> String {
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
        Type::Group(fields) => fields.iter().find_map(|(_, ty)| unknown_in(ty)),
        _ => None,
    }
}

fn contains_unknown(ty: &Type, id: usize) -> bool {
    match ty {
        Type::Unknown(other) => *other == id,
        Type::List(of) => contains_unknown(of, id),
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
            S::While(_, a) | S::For(_, _, a) => assigned_names(a, out),
            _ => {}
        }
    }
}

impl Scope {
    fn new(func: Option<usize>) -> Self {
        Scope { func, names: HashMap::new(), locals: Vec::new(), known: Some(HashSet::new()), loops: Vec::new(), returned: Vec::new(), bare_return: None, loop_slots: HashSet::new(), ended_loops: HashSet::new(), broken: HashSet::new(), slot_names: Vec::new() }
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
            self.agents.push(typed::Agent { name: a.name.clone(), about: a.about.clone(), model: a.model.clone(), tools });
        }
    }

    fn check_tool(&self, f: &ast::Func) -> Result<()> {
        if f.about.is_empty() {
            let msg = format!("say what \"{}\" does on its first line, like: \"Current weather for a city.\"", f.name);
            return err(f.line, f.col, msg).short(format!("{} needs a first line of text saying what it does", f.name));
        }
        if !is_plain(&f.name) {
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

    /// helper.ask("..."). If the answer is turned into another type, the model
    /// is told to answer in that form.
    fn ask(
        &mut self,
        scope: &mut Scope,
        agent: usize,
        method: &str,
        args: &[ast::Expr],
        answer: Option<&Type>,
        line: usize,
        col: usize,
    ) -> Result<typed::Expr> {
        let made = |ty, kind| typed::Expr { ty, line, kind, proof: Proof::default() };
        if method != "ask" {
            let name = &self.source.agents[agent].name;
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
        }
        let described = made(Type::Int, T::Agent(agent, answer.cloned()));
        Ok(made(Type::Str, T::Runtime("rt_agent_ask", vec![described, value], true)))
    }

    fn serve(&mut self, names: &[ast::Named], line: usize, col: usize) -> Result<typed::Stmt> {
        if self.serves {
            return err(line, col, "a program has one \"serve\"; put all its tools in that one").short("serve twice");
        }
        self.serves = true;
        let tools = self.tool_list(names);
        self.agents.push(typed::Agent { name: "serve".into(), about: String::new(), model: String::new(), tools });
        let described = typed::Expr { ty: Type::Int, line, kind: T::Agent(self.agents.len() - 1, None), proof: Proof::default() };
        let serve = T::Runtime("rt_serve", vec![described], false);
        Ok(typed::Stmt::new(TS::Expr(typed::Expr { ty: Type::Int, line, kind: serve, proof: Proof::default() })))
    }
}

impl<'a> Checker<'a> {
    /// Check a function, keeping any mistakes found in it.
    fn func(&mut self, index: usize) {
        let before = self.errors.len();
        let checked = self.func_body(index);
        self.note(checked);
        if self.errors.len() > before {
            self.failed[index] = true;
            // What it gives back was worked out from lines with mistakes.
            self.returns[index] = self.source.funcs[index].returns.clone();
        }
    }

    fn note<T>(&mut self, result: Result<T>) -> Option<T> {
        result.map_err(|e| if e.is_new() { self.errors.push(e) }).ok()
    }

    fn func_body(&mut self, index: usize) -> Result<()> {
        let source = self.source;
        let before = self.errors.len();
        let f = &source.funcs[index];
        self.started[index] = true;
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
                expr.visit_mut(&mut |e| match self.known_type(&e.ty) {
                    Ok(ty) => e.ty = ty,
                    Err(e) => {
                        problem.get_or_insert(e);
                    }
                });
            }
        });
        problem.map_or(Ok(()), Err)
    }

    fn known_type(&self, ty: &Type) -> Result<Type> {
        let ty = self.resolve(ty);
        if let Some(id) = unknown_in(&ty) {
            let (_, line, col) = self.unknowns[id];
            return err(line, col, "say what this list holds, like: xs is list[int] = []");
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
            if let Some(typed) = self.note(checked) {
                out.push(typed::Stmt { line: stmt.line, col: stmt.col, ..typed });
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
                let place = self.place(scope, place)?;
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
            S::For(name, over, body) => self.for_loop(scope, name, over, body, line, col),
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
                let f = &self.source.funcs[index];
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
                    let args = args.iter().map(|a| self.value(scope, a)).collect::<Result<_>>()?;
                    Ok(typed::Stmt::new(TS::Print(args)))
                }
                A::Method(base, name, args) if name == "add" => {
                    let list = self.place(scope, base)?;
                    let Type::List(of) = list.ty.clone() else {
                        return err(expr.line, expr.col, format!("{} has no \"add\"", self.show(&list.ty).a()));
                    };
                    let [item] = args.as_slice() else {
                        return err(expr.line, expr.col, "\"add\" takes 1 input");
                    };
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
        }
    }

    fn for_loop(
        &mut self,
        scope: &mut Scope,
        name: &str,
        over: &ast::Expr,
        body: &[ast::Stmt],
        line: usize,
        col: usize,
    ) -> Result<typed::Stmt> {
        if scope.names.contains_key(name) {
            return err(line, col, format!("\"{name}\" is already in use; give this loop another name"));
        }
        // range(end) or range(start, end)
        let range = match &over.kind {
            A::Call(called, args, None) if called == "range" => {
                let whole = |n| ast::Expr { kind: A::Int(n), line: over.line, col: over.col };
                let zero = whole(0);
                let (start, end) = match args.as_slice() {
                    [end] => (&zero, end),
                    [start, end] => (start, end),
                    _ => return err(over.line, over.col, "\"range\" takes an end, or a start and an end"),
                };
                let mut ends = Vec::new();
                for part in [start, end] {
                    let value = self.value(scope, part)?;
                    if value.ty != Type::Int {
                        return err(part.line, part.col, format!("\"range\" needs an int, not {}", self.show(&value.ty).a()));
                    }
                    ends.push(value);
                }
                Some((ends.remove(0), ends.remove(0)))
            }
            _ => None,
        };
        let (item, list) = match &range {
            Some(_) => (Type::Int, None),
            None => {
                let list = self.value(scope, over)?;
                match self.resolve(&list.ty) {
                    Type::List(of) => (*of, Some(list)),
                    Type::Str => {
                        let letters = T::Runtime("rt_str_chars", vec![list], false);
                        (Type::Str, Some(typed::Expr { ty: Type::list(Type::Str), line, kind: letters, proof: Proof::default() }))
                    }
                    other => {
                        let msg = format!("\"for\" goes through a list, text or range(...), not {}", other.a());
                        return err(over.line, over.col, msg);
                    }
                }
            }
        };
        let holder = list.as_ref().map(|list| {
            scope.locals.push(list.ty.clone());
            scope.slot_names.push(String::new());
            scope.locals.len() - 1
        });
        let slot = scope.add(name, item);
        scope.loop_slots.insert(slot);
        let before = scope.known.clone();
        if let Some(known) = &mut scope.known {
            known.insert(slot);
        }
        scope.loops.push(None);
        let body = self.block(scope, body);
        scope.loops.pop();
        scope.known = before;
        scope.names.remove(name);
        scope.ended_loops.insert(name.to_string());
        Ok(typed::Stmt::new(match (range, list, holder) {
            (Some((start, end)), ..) => TS::Range { slot, start, end, body },
            (_, Some(over), Some(holder)) => TS::For(typed::For { slot, over, holder, own_list: false, body }),
            _ => unreachable!("a loop goes through a range or a list"),
        }))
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
        let A::Name(name) = &base.kind else {
            return err(expr.line, expr.col, "this changes something nobody keeps; give it a name first");
        };
        if scope.names.get(name).is_some_and(|slot| scope.loop_slots.contains(slot)) {
            let msg = format!("\"{name}\" is a copy, so changing it would not change the list; use the position, like items[i]");
            return err(base.line, base.col, msg);
        }
        Ok(place)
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
        if let (A::Group(given), Some(want @ (Type::Record(_) | Type::Group(_)))) = (&expr.kind, &want) {
            let fields = self.fields(want).unwrap().to_vec();
            let extra = given.iter().find(|(name, _)| !fields.iter().any(|(f, _)| f == name));
            let missing = fields.iter().find(|(f, _)| !given.iter().any(|(name, _)| f == name));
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
                for (field, ty) in &fields {
                    let value = &given.iter().find(|(name, _)| name == field).unwrap().1;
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
                    if self.agent(scope, expr).is_some() {
                        return err(line, col, format!("\"{name}\" is an agent; ask it something with {name}.ask(\"...\")"))
                            .short(format!("{name} -> {name}.ask(...)"));
                    }
                    let known = scope.names.keys().map(String::as_str).chain(self.source.agents.iter().map(|a| a.name.as_str()));
                    let meant = closest(name, known.chain(self.by_name.keys().copied()).chain(BUILT_IN.iter().copied()));
                    let msg = if scope.func.is_some() && self.top_level_names.contains(name) {
                        format!("\"{name}\" is outside this function; pass it in as an input")
                    } else if scope.ended_loops.contains(name) {
                        format!("\"{name}\" only exists inside its loop")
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
            A::Binary(op, a, b) => {
                let op = *op;
                let mut a = self.value(scope, a)?;
                let mut b = self.value(scope, b)?;
                let equality = matches!(op, BinOp::Eq | BinOp::Ne);
                let order = matches!(op, BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge);
                let text = a.ty == Type::Str && b.ty == Type::Str;
                if op == BinOp::Add && !text && (a.ty == Type::Str || b.ty == Type::Str) {
                    let other = if a.ty == Type::Str { &b.ty } else { &a.ty };
                    let fix = if matches!(other, Type::Int | Type::Float | Type::Bool) {
                        format!("turn the {} into text first, like (x -> str)", other.name())
                    } else {
                        format!("it can't join {}", other.a())
                    };
                    return err(line, col, format!("\"+\" joins text to text; {fix}"))
                        .short(format!("+: {}, {}; use (x -> str)", a.ty.name(), b.ty.name()));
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
            A::Convert(inner, to) => {
                let inner = match &inner.kind {
                    A::Method(base, name, args) if *to != Type::Str && self.agent(scope, base).is_some() => {
                        let agent = self.agent(scope, base).unwrap();
                        let answer = self.ask(scope, agent, name, args, Some(to), line, col)?;
                        if *to == Type::Bool {
                            let yes = typed::Expr { ty: Type::Str, line, kind: T::Str("true".into()), proof: Proof::default() };
                            return made(Type::Bool, T::Binary(BinOp::Eq, Box::new(answer), Box::new(yes)));
                        }
                        answer
                    }
                    _ => self.value(scope, inner)?,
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
                made(to.clone(), T::Convert(Box::new(inner)))
            }
            A::Call(name, args, by) => {
                if BUILT_IN.contains(&name.as_str()) {
                    return self.built_in(scope, name, args, by.as_deref(), line, col);
                }
                if by.is_some() {
                    return err(line, col, "\"by=\" only works in max, min and sort");
                }
                if let Some(fields) = self.records.get(name).cloned() {
                    let values = self.inputs(scope, name, &fields, args, line, col)?;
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
                    let known = self.by_name.keys().copied().chain(BUILT_IN.iter().copied());
                    let meant = closest(name, known.chain(self.records.keys().map(String::as_str)));
                    return err(line, col, format!("there is no function called \"{name}\"{}", did_you_mean(meant)))
                        .short(unknown("", name, meant));
                };
                let source = self.source;
                let values = self.inputs(scope, name, &source.funcs[index].params, args, line, col)?;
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
                    self.unknowns.push((None, line, col));
                    return made(Type::list(Type::Unknown(self.unknowns.len() - 1)), T::List(values));
                }
                let mut of = values[0].ty.clone();
                for (value, item) in values.iter().zip(items).skip(1) {
                    if self.unify(&of, &value.ty) {
                        continue;
                    }
                    if let Some(both) = self.agree(&of, &value.ty) {
                        of = both;
                        continue;
                    }
                    if !(of.is_number() && value.ty.is_number()) {
                        let (a, b) = (self.resolve(&of).name(), self.resolve(&value.ty).name());
                        return err(item.line, item.col, format!("a list holds one kind of thing, not {a} and {b}"));
                    }
                    of = Type::Float;
                }
                let of = self.resolve(&of);
                let values = values.into_iter().map(|v| typed::Expr { ty: of.clone(), ..widen(v, &of) }).collect();
                made(Type::list(of), T::List(values))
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
                let base = self.value(scope, base)?;
                if matches!(field.as_str(), "length" | "len" | "size") && matches!(base.ty, Type::Str | Type::List(_)) {
                    return err(line, col, "use len(...) to count").short(format!(".{field} -> len(x)"));
                }
                let (index, ty) = self.field(&base.ty, field, line, col)?;
                made(ty, T::Field(Box::new(base), index))
            }
            A::Index(base, index) => {
                let base = self.value(scope, base)?;
                let at = self.value(scope, index)?;
                let ty = match &base.ty {
                    Type::List(of) => (**of).clone(),
                    Type::Str => Type::Str,
                    other => return err(line, col, format!("only a list or text has positions, not {}", other.a())),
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
                    other => err(line, col, format!("\"in\" looks inside a list or text, not {}", other.a())),
                }
            }
            A::Method(base, name, args) => {
                if matches!(&base.kind, A::Name(n) if n == "http" && !scope.names.contains_key("http")) {
                    return self.web(scope, name, args, line, col);
                }
                if let Some(agent) = self.agent(scope, base) {
                    return self.ask(scope, agent, name, args, None, line, col);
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

    /// Match what a call was given with what it needs.
    fn inputs(
        &mut self,
        scope: &mut Scope,
        name: &str,
        params: &[(String, Type)],
        args: &[ast::Expr],
        line: usize,
        col: usize,
    ) -> Result<Vec<typed::Expr>> {
        if args.len() != params.len() {
            let inputs = if params.len() == 1 { "input" } else { "inputs" };
            return err(line, col, format!("\"{name}\" takes {} {inputs}, not {}", params.len(), args.len()))
                .short(format!("{name} takes {} {inputs}, got {}", params.len(), args.len()));
        }
        let mut values = Vec::new();
        for (arg, (param, want)) in args.iter().zip(params) {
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
            _ => {}
        }
        let mut values = Vec::new();
        for arg in args {
            values.push(self.value(scope, arg)?);
        }
        let max = name == "max";
        if matches!(name, "max" | "min") && values.len() == 2 && by.is_none() {
            let b = values.pop().unwrap();
            let a = values.pop().unwrap();
            if !a.ty.is_number() || !b.ty.is_number() {
                return err(line, col, format!("\"{name}\" needs two numbers or a list, not {} and {}", a.ty.name(), b.ty.name()));
            }
            let ty = if a.ty == b.ty { a.ty.clone() } else { Type::Float };
            let (a, b) = (Box::new(widen(a, &ty)), Box::new(widen(b, &ty)));
            return made(ty, T::Pick { max, a, b });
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
        if name == "len" && value.ty == Type::Str {
            return made(Type::Int, T::Runtime("rt_str_len", vec![value], false));
        }
        let Type::List(of) = value.ty.clone() else {
            let what = if name == "len" { "a list or text" } else { "a list" };
            return err(line, col, format!("\"{name}\" needs {what}, not {}", value.ty.a()));
        };
        let list = Box::new(value);
        if name == "len" {
            return made(Type::Int, T::Len(list));
        }
        if name == "reverse" {
            return made(list.ty.clone(), T::Reverse(list));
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
            return made(list.ty.clone(), T::Sort(list, field));
        }
        made(*of, T::Best { list, field, max })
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
            _ => {
                let meant = closest(name, ["get", "post", "request"]);
                let rest = meant.map_or("; it has get, post and request".into(), |_| did_you_mean(meant));
                return err(line, col, format!("http has no \"{name}\"{rest}"))
                    .short(unknown("http.", name, meant));
            }
        };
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
        let mut values = self.inputs(scope, &format!("http.{name}"), &params, &rest, line, col)?;
        if let Some(body) = body {
            let value = self.value(scope, &body)?;
            let json = matches!(value.ty, Type::List(_) | Type::Record(_) | Type::Group(_));
            if !json && value.ty != Type::Str {
                return err(body.line, body.col, format!("a body is text, a group or a list, not {}", value.ty.a()));
            }
            let value = if json { typed::Expr { ty: Type::Str, line, kind: T::Convert(Box::new(value)), proof: Proof::default() } } else { value };
            values.insert(if name == "post" { 1 } else { 3 }, value);
            values.push(typed::Expr { ty: Type::Bool, line, kind: T::Bool(json), proof: Proof::default() });
        }
        Ok(typed::Expr { ty: returns, line, kind: T::Runtime(function, values, true), proof: Proof::default() })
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
            "insert" | "remove" | "index" | "extend" | "clear" => {
                return err(line, col, format!("\"{name}\" is not supported yet; a list has add and pop")).short(format!("no {name}"));
            }
            _ => {}
        }
        if name == "add" {
            return err(line, col, "\"add\" doesn't give back a value; put it on its own line");
        }
        if name == "pop" {
            let list = self.place(scope, base)?;
            let Type::List(of) = list.ty.clone() else {
                return err(line, col, format!("{} has no \"pop\"", list.ty.a()));
            };
            if !args.is_empty() {
                return err(line, col, "\"pop\" takes the last item, so it has no inputs");
            }
            return made(*of, T::Pop(Box::new(list)));
        }
        let base = self.value(scope, base)?;
        let texts = Type::list(Type::Str);
        // How many texts it takes, what it gives back, the runtime function, and whether it can fail.
        let (count, returns, function, line_needed) = match (&base.ty, name) {
            (Type::Str, "upper") => (0, Type::Str, "rt_str_upper", false),
            (Type::Str, "lower") => (0, Type::Str, "rt_str_lower", false),
            (Type::Str, "trim") => (0, Type::Str, "rt_str_trim", false),
            (Type::Str, "split") => (1, texts, "rt_str_split", true),
            (Type::Str, "replace") => (2, Type::Str, "rt_str_replace", false),
            (Type::Str, "starts_with") => (1, Type::Bool, "rt_str_starts_with", false),
            (Type::Str, "ends_with") => (1, Type::Bool, "rt_str_ends_with", false),
            (Type::List(of), "join") if **of == Type::Str => (1, Type::Str, "rt_list_join", false),
            (ty, _) => {
                let has: &[&str] = match ty {
                    Type::Str => &["upper", "lower", "trim", "split", "replace", "starts_with", "ends_with"],
                    Type::List(_) => &["add", "pop", "join"],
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
