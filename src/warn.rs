//! Finds lines whose work is lost. A value belongs to one variable, so changing
//! an input changes only the function's own copy; someone used to Python would
//! expect otherwise.

use crate::ast::{BinOp, Type};
use crate::error::Error;
use crate::typed::{Expr, ExprKind, Func, Page, Program, Stmt, StmtKind, each_stmt};

pub fn warnings(program: &Program) -> Vec<Error> {
    let effects = effects(program);
    let mut found = Vec::new();
    for (index, f) in program.funcs.iter().enumerate() {
        for slot in 0..f.params {
            let mut lost = Lost { slot, loops: Vec::new(), sites: Vec::new(), asks: Vec::new() };
            lost.block(&f.body, false, true);
            // A function that gives nothing back and shows nothing can only
            // have been written for its change to be seen.
            if f.returns.is_none() && !effects[index] {
                lost.sites.extend(changes(f, slot));
            }
            if let (Some((line, col)), []) = (lost.asks.into_iter().min(), &lost.sites[..]) {
                let (func, input) = (&f.name, &f.names[slot]);
                found.push(Error {
                    line,
                    col,
                    msg: format!(
                        "\"{func}\" goes on with its own copy of \"{input}\", so the conversation outside does not remember this. Give back \"{input}\" too, or ask a copy if this is meant, like aside = {input}"
                    ),
                    short: Some(format!("{func}: {input} forgets this; return {input} too")),
                });
            }
            if let Some((line, col)) = lost.sites.into_iter().min() {
                let (func, input) = (&f.name, &f.names[slot]);
                let call = call_example(program, index, slot);
                found.push(Error {
                    line,
                    col,
                    msg: format!(
                        "\"{func}\" changes only its own copy of \"{input}\", and the change is lost. End it with \"return {input}\", and call it like {call}"
                    ),
                    short: Some(format!("{func} loses change to {input}; return {input}")),
                });
            }
        }
    }
    for f in program.funcs.iter().chain([&program.main]) {
        all_unused(program, f, &f.body, false, &mut found);
    }
    let first = program.pages.iter().find(|page| page.line >> 32 == 0);
    if let (Some(page), false, None) = (first, program.is_site, &program.tests) {
        let msg = "nobody can open this page, because the program does not end with a line like serve on 8080".into();
        found.push(Error { line: page.line, col: page.col, msg, short: Some("missing serve on 8080".into()) });
    }
    program.pages.iter().for_each(|page| shown_as_text(program, page, &mut found));
    found.sort_by_key(|e| (e.line, e.col));
    found
}

/// A page that gives back tags in an ordinary text, which a browser then shows
/// letter by letter.
fn shown_as_text(program: &Program, page: &Page, found: &mut Vec<Error>) {
    if page.path.rsplit('/').next().is_some_and(|name| name.contains('.')) {
        return;
    }
    let body = &program.funcs[page.func].body;
    // It may say itself what kind of text this is.
    let mut says_more = false;
    each_stmt(body, &mut |stmt| {
        let mut look = |e: &Expr| says_more |= matches!(&e.kind, ExprKind::Runtime("rt_web_set_header", ..));
        stmt.exprs().into_iter().for_each(|e| e.visit(&mut look));
    });
    if says_more {
        return;
    }
    each_stmt(body, &mut |stmt| {
        let StmtKind::Return(Some(value)) = &stmt.kind else { return };
        let mut first = value;
        loop {
            first = match &first.kind {
                ExprKind::Mixed(parts) if !parts.is_empty() => &parts[0].0,
                ExprKind::Binary(BinOp::Add, a, _) => a,
                _ => break,
            };
        }
        let is_tag = |text: &str| text.trim_start().strip_prefix('<').is_some_and(|rest| rest.starts_with(|c: char| c == '!' || c.is_ascii_alphabetic()));
        if matches!(&first.kind, ExprKind::Str(text) if value.ty == Type::Str && is_tag(text)) {
            let msg = "this is shown as plain text, tags and all; to make a web page, put an h before the quotes: h\"<p>...</p>\"".into();
            found.push(Error { line: value.line, col: stmt.col, msg, short: Some("page returns tags as text; use h\"...\"".into()) });
        }
    });
}

/// Whether a runtime function does something that can be noticed outside the program.
fn acts_outside(name: &str) -> bool {
    name.starts_with("rt_http")
        || name.starts_with("rt_web")
        || matches!(name, "rt_agent_ask" | "rt_serve" | "rt_input" | "rt_run" | "rt_exit" | "rt_fail_with" | "rt_time_sleep" | "rt_random_seed")
        || matches!(name, "rt_file_write" | "rt_file_replace" | "rt_file_append" | "rt_file_delete" | "rt_file_make_folder" | "rt_sqlite_run" | "rt_sqlite_together")
}

/// Which functions print something or use the web, themselves or through others.
fn effects(program: &Program) -> Vec<bool> {
    let mut out = vec![false; program.funcs.len()];
    loop {
        let before = out.clone();
        for (index, f) in program.funcs.iter().enumerate() {
            each_stmt(&f.body, &mut |stmt| {
                out[index] |= match &stmt.kind {
                    StmtKind::Print(..) => true,
                    StmtKind::Parallel(p) => p.jobs.iter().any(|job| before[job.func]),
                    _ => false,
                };
                for e in stmt.exprs() {
                    e.visit(&mut |e| {
                        match &e.kind {
                            ExprKind::Call(other, _) => out[index] |= before[*other],
                            ExprKind::Runtime(name, ..) => out[index] |= acts_outside(name),
                            ExprKind::Ask { .. } => out[index] = true,
                            _ => {}
                        }
                    });
                }
            });
        }
        if out == before {
            return out;
        }
    }
}

/// Where a local is changed in place.
fn changes(f: &Func, slot: usize) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    each_stmt(&f.body, &mut |stmt| {
        if changed_by(stmt) == Some(slot) {
            out.push((stmt.line, stmt.col));
        }
    });
    out
}

/// The local that a statement does nothing but change.
fn changed_by(stmt: &Stmt) -> Option<usize> {
    match &stmt.kind {
        StmtKind::Set(place, _) | StmtKind::Add(place, _) | StmtKind::Insert(place, ..) => place.root(),
        StmtKind::Expr(e) => e.changes()?.root(),
        _ => None,
    }
}

/// Follows one local backwards to find changes that nothing reads afterwards.
struct Lost {
    slot: usize,
    /// Whether it is read after a "break" and after a "continue", for each loop.
    loops: Vec<(bool, bool)>,
    sites: Vec<(usize, usize)>,
    /// The same for conversations that go on, where the answer is used.
    asks: Vec<(usize, usize)>,
}

impl Lost {
    fn block(&mut self, body: &[Stmt], after: bool, note: bool) -> bool {
        body.iter().rev().fold(after, |after, stmt| self.stmt(stmt, after, note))
    }

    /// Whether the local is read from here on, given whether it is read after.
    fn stmt(&mut self, stmt: &Stmt, after: bool, note: bool) -> bool {
        let slot = self.slot;
        let reads = |e: &Expr| {
            let mut found = false;
            e.visit(&mut |e| found |= matches!(e.kind, ExprKind::Local { slot: s, .. } if s == slot));
            found
        };
        if changed_by(stmt) == Some(slot) {
            if !after && note {
                self.sites.push((stmt.line, stmt.col));
            }
            // Finding the place does not count as reading it, but working out
            // the new value or a position does.
            return match &stmt.kind {
                StmtKind::Set(place, value) | StmtKind::Add(place, value) => after || reads(value) || positions(place, &reads),
                StmtKind::Insert(place, at, value) => after || reads(value) || reads(at) || positions(place, &reads),
                _ => after,
            };
        }
        if stmt.bodies().is_empty() && note {
            // Whether it is read again once the last question was asked.
            let read_after = after && !matches!(&stmt.kind, StmtKind::Return(_)) && !matches!(&stmt.kind, StmtKind::Assign(to, _) if *to == slot);
            let (mut asked, mut again) = (None, read_after);
            for e in stmt.exprs() {
                e.visit(&mut |e| match &e.kind {
                    ExprKind::Ask { talk, .. } if talk.root() == Some(slot) => (asked, again) = (Some(e.line), read_after),
                    ExprKind::Local { slot: s, .. } if *s == slot => again = true,
                    _ => {}
                });
            }
            if let (Some(line), false) = (asked, again) {
                self.asks.push((line, stmt.col));
            }
        }
        match &stmt.kind {
            StmtKind::Assign(to, value) => (after && *to != slot) || reads(value),
            StmtKind::If(cond, then, other) => {
                let then = self.block(then, after, note);
                let other = self.block(other, after, note);
                then || other || reads(cond)
            }
            StmtKind::While(..) | StmtKind::For(_) | StmtKind::Range { .. } => {
                let head = stmt.exprs().into_iter().any(reads);
                let again = head && matches!(stmt.kind, StmtKind::While(..));
                let body = stmt.bodies()[0];
                let mut top = after || again;
                loop {
                    self.loops.push((after, top));
                    let read = self.block(body, top, false) || top;
                    self.loops.pop();
                    if read == top {
                        break;
                    }
                    top = read;
                }
                self.loops.push((after, top));
                self.block(body, top, note);
                self.loops.pop();
                top || head
            }
            StmtKind::Try(t) => {
                // Every line may be the last one before the "except".
                let failed = self.block(&t.handler, after, note);
                self.block(&t.body, after || failed, note && !failed) || failed
            }
            StmtKind::Break => self.loops.last().unwrap().0,
            StmtKind::Continue => self.loops.last().unwrap().1,
            StmtKind::Return(value) => value.as_ref().is_some_and(reads),
            _ => after || stmt.exprs().into_iter().any(reads),
        }
    }
}

/// Whether working out a position inside a place reads the local.
fn positions(place: &Expr, reads: &impl Fn(&Expr) -> bool) -> bool {
    match &place.kind {
        ExprKind::Index(base, at) => reads(at) || positions(base, reads),
        ExprKind::Field(base, _) => positions(base, reads),
        _ => false,
    }
}

fn local_name<'a>(f: &'a Func, e: &Expr) -> Option<&'a str> {
    match &e.kind {
        ExprKind::Local { slot, .. } => Some(&f.names[*slot]),
        _ => None,
    }
}

/// name = func(name), with "..." for any other inputs.
fn assignment(func: &str, name: &str, at: usize, count: usize) -> String {
    let before = if at > 0 { "..., " } else { "" };
    let after = if at + 1 < count { ", ..." } else { "" };
    format!("{name} = {func}({before}{name}{after})")
}

/// How to call a function so that its change is kept, in the words of the
/// first call to it.
fn call_example(program: &Program, index: usize, input: usize) -> String {
    let mut name = None;
    for f in program.funcs.iter().chain([&program.main]) {
        each_stmt(&f.body, &mut |stmt| {
            for e in stmt.exprs() {
                e.visit(&mut |e| {
                    if let ExprKind::Call(called, args) = &e.kind {
                        if *called == index && name.is_none() {
                            name = local_name(f, &args[input]).map(str::to_string);
                        }
                    }
                });
            }
        });
    }
    let f = &program.funcs[index];
    assignment(&f.name, name.as_deref().unwrap_or("x"), input, f.params)
}

fn all_unused(program: &Program, f: &Func, body: &[Stmt], tried: bool, found: &mut Vec<Error>) {
    for stmt in body {
        if let StmtKind::Expr(value) = &stmt.kind {
            found.extend(unused(program, f, stmt, value, tried));
        }
        for (i, body) in stmt.bodies().into_iter().enumerate() {
            let in_try = matches!(stmt.kind, StmtKind::Try(_)) && i == 0;
            all_unused(program, f, body, tried || in_try, found);
        }
    }
}

/// A line that works something out and then does nothing with it. In a "try"
/// that can be useful: it shows whether it works.
fn unused(program: &Program, f: &Func, stmt: &Stmt, value: &Expr, tried: bool) -> Option<Error> {
    let warning = |msg: String, short: String| Some(Error { line: stmt.line, col: stmt.col, msg, short: Some(short) });
    let thrown_away = |func: &str, what: &str, fix: String| {
        warning(
            format!("\"{func}\" gives back {what}, and this line throws it away. Write {fix}"),
            format!("{func} result unused -> {fix}"),
        )
    };
    match &value.kind {
        ExprKind::Sort(list, _) | ExprKind::Rearrange(list, _) => {
            let func = match &value.kind {
                ExprKind::Rearrange(_, "rt_list_shuffle") => "random.shuffle",
                ExprKind::Rearrange(..) => "reverse",
                _ => "sort",
            };
            let fix = assignment(func, local_name(f, list).unwrap_or("xs"), 0, 1);
            thrown_away(func, "a new list", fix)
        }
        ExprKind::Call(index, args) => {
            let called = &program.funcs[*index];
            let input = (0..called.params)
                .find(|i| called.returns.as_ref() == Some(&called.locals[*i]) && !changes(called, *i).is_empty())?;
            let fix = assignment(&called.name, local_name(f, &args[input])?, input, called.params);
            thrown_away(&called.name, "the changed value", fix)
        }
        _ => {
            let mut acts = tried;
            value.visit(&mut |e| {
                acts |= match &e.kind {
                    ExprKind::Call(..) | ExprKind::Pop(..) | ExprKind::Ask { .. } => true,
                    ExprKind::Runtime(name, ..) => acts_outside(name),
                    _ => false,
                }
            });
            if acts {
                return None;
            }
            warning("this line does nothing, because its result is not used".into(), "result unused".into())
        }
    }
}
