//! "parallel": lines that run at the same time, and loops whose rounds do.
//!
//! What runs becomes a function of its own. It is given the variables around it
//! that it uses, and only looks at them. Nothing else is shared, so two of them
//! can never get in each other's way. What they make is handed to the lines
//! around them once all are done, in the order the lines or rounds are written.

use super::*;

/// What lines do with the variables around them.
#[derive(Default)]
struct Uses {
    reads: Vec<ast::Named>,
    /// Given a completely new value.
    replaces: Vec<ast::Named>,
    /// Only added to: xs.add(x), n += 1, n -= 1, d[key] = x
    adds: Vec<(ast::Named, Adds)>,
    /// A "break" or "return" that would leave the lines.
    ends: Vec<(&'static str, usize, usize)>,
}

#[derive(Clone, Copy, PartialEq)]
enum Adds {
    Item,
    Plus,
    Minus,
    Key,
}

impl Uses {
    fn of(body: &[ast::Stmt]) -> Uses {
        let mut uses = Uses::default();
        uses.block(body, false);
        uses
    }

    fn read(&mut self, expr: &ast::Expr) {
        names_in(expr, &mut |e| self.reads.extend(named(e)));
    }

    fn block(&mut self, body: &[ast::Stmt], in_loop: bool) {
        for stmt in body {
            self.stmt(stmt, in_loop);
        }
    }

    fn stmt(&mut self, stmt: &ast::Stmt, in_loop: bool) {
        let here = |name: &String| ast::Named { name: name.clone(), line: stmt.line, col: stmt.col };
        match &stmt.kind {
            S::Assign(name, value) => match &value.kind {
                A::Binary(op @ (ast::BinOp::Add | ast::BinOp::Sub), a, more) if named(a).is_some_and(|a| a.name == *name) => {
                    self.adds.push((here(name), if *op == ast::BinOp::Add { Adds::Plus } else { Adds::Minus }));
                    self.read(more);
                }
                _ => {
                    self.replaces.push(here(name));
                    self.read(value);
                }
            },
            S::Declare(name, _, value) => {
                self.replaces.push(here(name));
                value.iter().for_each(|value| self.read(value));
            }
            S::Set(place, value) => {
                self.read(value);
                match &place.kind {
                    A::Index(dict, key) if named(dict).is_some() => {
                        self.adds.extend(named(dict).map(|dict| (dict, Adds::Key)));
                        self.read(key);
                    }
                    _ => self.read(place),
                }
            }
            S::Expr(expr) => match &expr.kind {
                A::Method(list, name, items) if name == "add" && named(list).is_some() => {
                    self.adds.extend(named(list).map(|list| (list, Adds::Item)));
                    items.iter().for_each(|item| self.read(item));
                }
                _ => self.read(expr),
            },
            S::For(_, over, body) => {
                self.read(over);
                self.block(body, true);
            }
            // These say themselves what is wrong with a "break" inside.
            S::ParallelFor(_, over, body) => {
                self.read(over);
                self.block(body, true);
            }
            S::Parallel(body) => self.block(body, true),
            S::While(cond, body) => {
                self.read(cond);
                self.block(body, true);
            }
            S::If(cond, then, other) => {
                self.read(cond);
                self.block(then, in_loop);
                self.block(other, in_loop);
            }
            S::Try(body, _, handler) => {
                self.block(body, in_loop);
                self.block(handler, in_loop);
            }
            S::Assert(cond) | S::ServeOn(cond) => self.read(cond),
            S::Return(value) => {
                self.ends.push(("return", stmt.line, stmt.col));
                value.iter().for_each(|value| self.read(value));
            }
            S::Break if !in_loop => self.ends.push(("break", stmt.line, stmt.col)),
            S::Break | S::Continue | S::Serve(_) => {}
        }
    }
}

fn named(expr: &ast::Expr) -> Option<ast::Named> {
    let A::Name(name) = &expr.kind else { return None };
    Some(ast::Named { name: name.clone(), line: expr.line, col: expr.col })
}

/// A variable that every round adds to, and what it is to begin with.
struct Gathered {
    name: String,
    ty: Type,
    start: A,
}

impl Checker<'_> {
    /// parallel for names in over: body
    pub(super) fn parallel_for(
        &mut self,
        scope: &mut Scope,
        names: &[ast::Named],
        over: &ast::Expr,
        body: &[ast::Stmt],
        line: usize,
        col: usize,
    ) -> Result<typed::Stmt> {
        for ast::Named { name, line, col } in names {
            if scope.names.contains_key(name) {
                return err(*line, *col, format!("\"{name}\" is already in use; give this loop another name"));
            }
        }
        let expr = |kind| ast::Expr { kind, line, col };
        let name = |name: &str| expr(A::Name(name.into()));
        let stmt = |kind| ast::Stmt { kind, line, col };
        let first_name = names[..1].to_vec();

        // The rounds are shared out. Each function gets some that follow each
        // other: a part of the list and the position of its first item, or
        // the first and last number.
        let mut extra: Vec<(String, typed::Expr)> = Vec::new();
        let mut inside = body.to_vec();
        let (over, mut given, rounds) = match self.range(scope, over)? {
            Some(_) if names.len() > 1 => {
                return err(names[1].line, names[1].col, "\"range\" gives one number at a time, so this loop has one name");
            }
            Some((start, end, Some(step))) => {
                // The rounds are counted, and each works out its own number.
                let mut keep = |checker: &mut Self, called: &str, value: typed::Expr| {
                    let slot = scope.add(&format!("range {}", scope.locals.len()), Type::Int);
                    checker.before.push(typed::Stmt::new(TS::Assign(slot, value)));
                    extra.push((called.into(), local(Type::Int, line, slot)));
                    local(Type::Int, line, slot)
                };
                let step_line = step.line;
                let [start, end, step] = [(".first", start), (".last", end), (".step", step)].map(|(called, value)| keep(self, called, value));
                let made = |kind| typed::Expr { ty: Type::Int, line: step_line, kind, proof: Proof::default() };
                let count = made(T::Runtime("rt_range_len", vec![start, end, step], true));
                let far = expr(A::Binary(ast::BinOp::Mul, Box::new(name(".round")), Box::new(name(".step"))));
                let number = expr(A::Binary(ast::BinOp::Add, Box::new(name(".first")), Box::new(far)));
                inside.insert(0, stmt(S::Assign(names[0].name.clone(), number)));
                let rounds = vec![ast::Named { name: ".round".into(), line, col }];
                let numbers = expr(A::Call("range".into(), vec![name(".from"), name(".to")], None));
                let given = vec![(".from".to_string(), Type::Int), (".to".to_string(), Type::Int)];
                (typed::Over::Range(made(T::Int(0)), count), given, S::For(rounds, numbers, inside))
            }
            Some((start, end, None)) => {
                let numbers = expr(A::Call("range".into(), vec![name(".from"), name(".to")], None));
                let given = vec![(".from".to_string(), Type::Int), (".to".to_string(), Type::Int)];
                (typed::Over::Range(start, end), given, S::For(first_name, numbers, inside))
            }
            None => {
                let (parts, mut list) = self.loop_parts(scope, over, names.len())?;
                let first = |line, col| ast::Named { name: ".i".into(), line, col };
                let mut each = first_name;
                if let Type::Dict(..) = list.ty {
                    if let [_, value] = names {
                        // The value is looked up again for each key.
                        inside.insert(0, stmt(S::Assign(value.name.clone(), expr(A::Index(Box::new(name(".dict")), Box::new(name(&names[0].name)))))));
                        let slot = scope.add(&format!("over {}", scope.locals.len()), list.ty.clone());
                        extra.push((".dict".into(), local(list.ty.clone(), line, slot)));
                        self.before.push(typed::Stmt::new(TS::Assign(slot, list)));
                        list = local(scope.locals[slot].clone(), line, slot);
                    }
                    let kind = kind(&list.ty);
                    let ty = Type::list(parts[0].1.clone());
                    list = typed::Expr { ty, line, kind: T::Runtime("rt_dict_keys", vec![list, kind], false), proof: Proof::default() };
                } else if let [position, item] = names {
                    let place = expr(A::Binary(ast::BinOp::Add, Box::new(name(".i")), Box::new(name(".first"))));
                    inside.insert(0, stmt(S::Assign(position.name.clone(), place)));
                    each = vec![first(line, col), item.clone()];
                }
                let given = vec![(".items".to_string(), list.ty.clone()), (".first".to_string(), Type::Int)];
                (typed::Over::List(list), given, S::For(each, name(".items"), inside))
            }
        };

        let uses = Uses::of(body);
        if let Some((word, line, col)) = uses.ends.first() {
            let msg = format!("\"{word}\" can't end a \"parallel for\", because its rounds run at the same time");
            return err(*line, *col, msg).short(format!("no {word} in parallel for"));
        }
        let gathered = self.gathered(scope, &uses)?;
        let reads = uses.reads.iter().filter(|name| !names.iter().any(|n| n.name == name.name));
        let (mut params, mut inputs) = self.looked_at(scope, reads.cloned())?;
        for (name, value) in extra {
            params.push((name, value.ty.clone()));
            inputs.push(value);
        }
        params.append(&mut given);

        // Each function starts with nothing in what it adds to, and gives that back.
        let mut lines = Vec::new();
        for g in &gathered {
            let start = expr(g.start.clone());
            lines.push(stmt(match unknown_in(&g.ty) {
                None => S::Declare(g.name.clone(), g.ty.clone(), Some(start)),
                Some(_) => S::Assign(g.name.clone(), start),
            }));
        }
        lines.push(stmt(rounds));
        if !gathered.is_empty() {
            let all = gathered.iter().map(|g| (g.name.clone(), name(&g.name))).collect();
            lines.push(stmt(S::Return(Some(expr(A::Group(all))))));
        }
        let (func, results) = self.runner(".rounds", params, lines, line, col)?;

        let mut lines = Vec::new();
        let slots: Vec<usize> = results.iter().map(|ty| self.result(scope, ty)).collect();
        for (g, slot) in gathered.iter().zip(&slots) {
            let made = name(&scope.slot_names[*slot]);
            lines.push(stmt(match g.ty {
                Type::Dict(..) => {
                    let [k, v] = [".k", ".v"].map(|name| ast::Named { name: name.into(), line, col });
                    let place = expr(A::Index(Box::new(name(&g.name)), Box::new(name(".k"))));
                    S::For(vec![k, v], made, vec![stmt(S::Set(place, name(".v")))])
                }
                _ => S::Assign(g.name.clone(), expr(A::Binary(ast::BinOp::Add, Box::new(name(&g.name)), Box::new(made)))),
            }));
        }
        let mut own = HashSet::new();
        assigned_names(body, &mut own);
        for name in own.into_iter().chain(names.iter().map(|n| n.name.clone())) {
            if !scope.names.contains_key(&name) {
                scope.ended.insert(name, "\"parallel for\"");
            }
        }
        let job = typed::Job { func, inputs, results: slots };
        self.and_then(scope, typed::Parallel { jobs: vec![job], over: Some(over) }, &lines)
    }

    /// parallel: and lines that each make one thing.
    pub(super) fn parallel(&mut self, scope: &mut Scope, body: &[ast::Stmt]) -> Result<typed::Stmt> {
        let mut made: Vec<(&String, usize)> = Vec::new();
        for stmt in body {
            let (S::Assign(name, _) | S::Declare(name, _, Some(_))) = &stmt.kind else { continue };
            if made.iter().any(|(other, _)| *other == name) {
                return err(stmt.line, stmt.col, format!("two lines of this \"parallel\" give \"{name}\" a value, and they run at the same time"))
                    .short(format!("{name} set twice in parallel"));
            }
            made.push((name, stmt.line));
        }
        let (mut jobs, mut after) = (Vec::new(), Vec::new());
        for stmt in body {
            let (line, col) = (stmt.line, stmt.col);
            let value = match &stmt.kind {
                S::Assign(_, value) | S::Declare(_, _, Some(value)) => value,
                S::Expr(value) if matches!(value.kind, A::Call(..) | A::Method(..)) => value,
                _ => {
                    return err(line, col, "each line of a \"parallel\" has to be name = ... or a call; put the rest in a func")
                        .short("parallel: only name = ... or a call");
                }
            };
            let mut uses = Uses::default();
            uses.read(value);
            for name in &uses.reads {
                if made.iter().any(|(other, at)| **other == name.name && *at != line) {
                    let msg = format!("\"{}\" gets its value on another line of this \"parallel\", which runs at the same time", name.name);
                    return err(name.line, name.col, msg).short(format!("{} is made in the same parallel", name.name));
                }
            }
            let (params, inputs) = self.looked_at(scope, uses.reads.into_iter())?;
            let keeps = !matches!(stmt.kind, S::Expr(_));
            let kind = if keeps {
                S::Return(Some(ast::Expr { kind: A::Group(vec![("made".into(), value.clone())]), ..value.clone() }))
            } else {
                stmt.kind.clone()
            };
            let (func, results) = self.runner(".line", params, vec![ast::Stmt { kind, line, col }], line, col)?;
            let slots: Vec<usize> = results.iter().map(|ty| self.result(scope, ty)).collect();
            if let Some(slot) = slots.first() {
                let result = ast::Expr { kind: A::Name(scope.slot_names[*slot].clone()), ..value.clone() };
                let kind = match &stmt.kind {
                    S::Declare(name, ty, _) => S::Declare(name.clone(), ty.clone(), Some(result)),
                    S::Assign(name, _) => S::Assign(name.clone(), result),
                    _ => unreachable!("only these keep what they make"),
                };
                after.push(ast::Stmt { kind, line, col });
            }
            jobs.push(typed::Job { func, inputs, results: slots });
        }
        self.and_then(scope, typed::Parallel { jobs, over: None }, &after)
    }

    /// The variables that every round adds to.
    fn gathered(&mut self, scope: &mut Scope, uses: &Uses) -> Result<Vec<Gathered>> {
        let mut found: Vec<Gathered> = Vec::new();
        for ast::Named { name, line, col } in &uses.replaces {
            if let Some(&slot) = scope.names.get(name) {
                return shared(name, &self.resolve(&scope.locals[slot]), *line, *col);
            }
        }
        for (named, how) in &uses.adds {
            if !scope.names.contains_key(&named.name) || found.iter().any(|g| g.name == named.name) {
                continue;
            }
            let value = ast::Expr { kind: A::Name(named.name.clone()), line: named.line, col: named.col };
            // xs += [x] gives the name a new value, and the others change the old one.
            let ty = match how {
                Adds::Plus | Adds::Minus => self.value(scope, &value)?.ty,
                Adds::Item | Adds::Key => self.place(scope, &value)?.ty,
            };
            let start = match (&ty, how) {
                (Type::List(_), Adds::Item | Adds::Plus) => A::List(Vec::new()),
                (Type::Dict(..), Adds::Key) => A::Dict(Vec::new()),
                (Type::Int, Adds::Plus | Adds::Minus) => A::Int(0),
                (Type::Float, Adds::Plus | Adds::Minus) => A::Float(0.0),
                (Type::Str, Adds::Plus) => A::Str(String::new()),
                _ => return shared(&named.name, &ty, named.line, named.col),
            };
            found.push(Gathered { name: named.name.clone(), ty, start });
        }
        for ast::Named { name, line, col } in &uses.reads {
            if found.iter().any(|g| g.name == *name) {
                let msg = format!("every round adds to \"{name}\" at the same time, so none of them can read it; do that after the loop");
                return err(*line, *col, msg).short(format!("can't read {name} in parallel for; it is being added to"));
            }
        }
        Ok(found)
    }

    /// The variables of these names that exist here, as inputs for a function.
    fn looked_at(&mut self, scope: &mut Scope, names: impl Iterator<Item = ast::Named>) -> Result<(Vec<(String, Type)>, Vec<typed::Expr>)> {
        let (mut params, mut inputs): (Vec<(String, Type)>, Vec<typed::Expr>) = (Vec::new(), Vec::new());
        for ast::Named { name, line, col } in names {
            if params.iter().any(|(p, _)| *p == name) || !scope.names.contains_key(&name) && !scope.broken.contains(&name) {
                continue;
            }
            let value = self.value(scope, &ast::Expr { kind: A::Name(name.clone()), line, col })?;
            params.push((name, value.ty.clone()));
            inputs.push(value);
        }
        Ok((params, inputs))
    }

    /// Make a function of these lines, and one around it in the form that the
    /// runtime wants: it takes one group with all the inputs, and gives back a
    /// group. Also gives the types of what is in that.
    fn runner(&mut self, name: &str, params: Vec<(String, Type)>, body: Vec<ast::Stmt>, line: usize, col: usize) -> Result<(usize, Vec<Type>)> {
        let count = params.len();
        let name = format!("{name}{}", self.funcs.len());
        let index = self.add_func(Rc::new(ast::Func { name: name.clone(), params, body, line, col, ..Default::default() }));
        let (true, Some(f)) = (!self.failed[index], &self.done[index]) else { return already_reported() };
        let made = |ty, kind| typed::Expr { ty, line, kind, proof: Proof::default() };
        let input = Type::Group((0..count).map(|i| (f.names[i].clone(), f.locals[i].clone())).collect());
        let part = |i: usize| made(f.locals[i].clone(), T::Field(Box::new(local(input.clone(), line, 0)), i));
        let call = T::Call(index, (0..count).map(part).collect());
        let returns = f.returns.clone();
        let body = match &returns {
            Some(ty) => TS::Return(Some(made(ty.clone(), call))),
            None => TS::Expr(made(Type::Nothing, call)),
        };
        let results = match &returns {
            Some(Type::Group(fields)) => fields.iter().map(|(_, ty)| ty.clone()).collect(),
            _ => Vec::new(),
        };
        let runner = self.funcs.len();
        self.funcs.push(Rc::new(ast::Func::default()));
        self.returns.push(returns.clone());
        self.started.push(true);
        self.failed.push(false);
        self.done.push(Some(typed::Func {
            name: format!("{name}.run"),
            params: 1,
            locals: vec![input],
            names: vec![String::new()],
            returns,
            body: vec![typed::Stmt { line, col, ..typed::Stmt::new(body) }],
            ..Default::default()
        }));
        Ok((runner, results))
    }

    /// A place for something that is made in parallel.
    fn result(&mut self, scope: &mut Scope, ty: &Type) -> usize {
        // No name in the source has a space in it.
        let slot = scope.add(&format!("result {}", scope.locals.len()), ty.clone());
        if let Some(known) = &mut scope.known {
            known.insert(slot);
        }
        slot
    }

    /// Run something in parallel, and then these lines.
    fn and_then(&mut self, scope: &mut Scope, parallel: typed::Parallel, lines: &[ast::Stmt]) -> Result<typed::Stmt> {
        self.before.push(typed::Stmt::new(TS::Parallel(parallel)));
        for stmt in lines {
            let mut before = std::mem::take(&mut self.before);
            let typed = self.stmt(scope, stmt)?;
            before.append(&mut self.before);
            before.push(typed);
            self.before = before;
        }
        Ok(typed::Stmt::new(TS::Nothing))
    }
}

pub(super) fn shared<T>(name: &str, ty: &Type, line: usize, col: usize) -> Result<T> {
    let (can, short) = match ty {
        Type::List(_) => (format!("add to it, with {name}.add(x)"), format!("only {name}.add(x)")),
        Type::Dict(..) => (format!("add to it, with {name}[key] = x"), format!("only {name}[key] = x")),
        Type::Int | Type::Float | Type::Str => (format!("add to it, with {name} += x"), format!("only {name} += x")),
        _ => ("read it".to_string(), format!("only read {name}")),
    };
    let msg = format!("\"{name}\" is outside this \"parallel for\", whose rounds run at the same time, so they can only {can}");
    err(line, col, msg).short(format!("{short} in parallel for"))
}
