//! Ritsu's own optimizer. It works out what numbers can be at each point of a
//! program, and marks the checks that can never fail, so that no code is made
//! for them. It changes nothing else: a check that might fail stays.
//!
//! For each whole number it knows the smallest and largest value it can have,
//! and which lists it is certainly below the length of. "i in range(len(xs))"
//! says that i is at least 0 and below len(xs), so xs[i] needs no check, as
//! long as nothing makes xs shorter in between.

use std::collections::HashMap;

use crate::typed::{BinOp, Expr, ExprKind, Func, Part, Program, Stmt, StmtKind, Type, each_stmt};

/// A list that has a name: a local, or a field of one.
type Place = (usize, Vec<usize>);

const LOWEST: i128 = i64::MIN as i128;
const HIGHEST: i128 = i64::MAX as i128;
/// No computer has room for a list or text longer than this.
const LONGEST: i128 = 1 << 59;

#[derive(Clone, Debug, PartialEq)]
struct Fact {
    low: i128,
    high: i128,
    /// The value is at most the length of this list plus this number.
    below: Vec<(Place, i128)>,
}

impl Fact {
    fn any() -> Fact {
        Fact { low: LOWEST, high: HIGHEST, below: Vec::new() }
    }

    fn between(low: i128, high: i128) -> Fact {
        Fact { low, high, below: Vec::new() }
    }

    /// What is known about a result, given that it was checked to fit.
    fn fitted(mut self) -> Fact {
        self.low = self.low.clamp(LOWEST, HIGHEST);
        self.high = self.high.clamp(LOWEST, HIGHEST);
        self
    }

    fn plus(&self, by: i128) -> Fact {
        let below = self.below.iter().map(|(place, at_most)| (place.clone(), at_most + by)).collect();
        Fact { low: self.low + by, high: self.high + by, below }
    }

    /// Both facts are true.
    fn and(&mut self, other: &Fact) {
        self.low = self.low.max(other.low);
        self.high = self.high.min(other.high);
        for (place, at_most) in &other.below {
            match self.below.iter_mut().find(|(p, _)| p == place) {
                Some((_, known)) => *known = (*known).min(*at_most),
                None => self.below.push((place.clone(), *at_most)),
            }
        }
    }

    /// One of the two facts is true.
    fn or(&self, other: &Fact) -> Fact {
        let both = |(place, a): &(Place, i128)| {
            other.below.iter().find(|(p, _)| p == place).map(|(_, b)| (place.clone(), *a.max(b)))
        };
        Fact {
            low: self.low.min(other.low),
            high: self.high.max(other.high),
            below: self.below.iter().filter_map(both).collect(),
        }
    }

    /// If this is a position in that list, it is certainly inside.
    fn inside(&self, list: &Place) -> bool {
        self.low >= 0 && self.below.iter().any(|(place, at_most)| place == list && *at_most <= -1)
    }
}

/// What is known about each whole-number local at one point of the program.
#[derive(Clone, Default)]
struct Known(HashMap<usize, Fact>);

pub fn optimize(program: &mut Program) {
    for f in program.funcs.iter_mut().chain([&mut program.main]) {
        let mut body = std::mem::take(&mut f.body);
        Optimizer { func: f }.block(&mut body, Some(Known::default()));
        f.body = body;
    }
}

/// The list an expression names, if it is that simple.
fn place(e: &Expr) -> Option<Place> {
    match &e.kind {
        ExprKind::Local { slot, .. } => Some((*slot, Vec::new())),
        ExprKind::Field(base, index) => {
            let (slot, mut path) = place(base)?;
            path.push(*index);
            Some((slot, path))
        }
        _ => None,
    }
}

impl Known {
    fn of(&self, slot: usize) -> Fact {
        self.0.get(&slot).cloned().unwrap_or_else(Fact::any)
    }

    /// Lists that match may have become shorter, or be other lists now.
    fn forget_lengths(&mut self, gone: impl Fn(&Place) -> bool) {
        for fact in self.0.values_mut() {
            fact.below.retain(|(place, _)| !gone(place));
        }
    }

    /// Anything in this expression that takes items off lists.
    fn after_pops(&mut self, e: &Expr) {
        e.visit(&mut |e| {
            if let ExprKind::Pop(list, _) = &e.kind {
                if let Some(root) = list.root() {
                    self.forget_lengths(|(slot, _)| *slot == root);
                }
            }
        });
    }

    /// Something is stored in this place.
    fn after_set(&mut self, target: &Expr) {
        // An item was changed: no list that has a name changed its length.
        let Some((slot, path)) = place(target) else { return };
        self.forget_lengths(|(s, p)| *s == slot && p.starts_with(&path));
    }

    fn assign(&mut self, slot: usize, fact: Fact) {
        self.forget_lengths(|(s, _)| *s == slot);
        self.0.insert(slot, fact);
    }

    fn or(&self, other: &Known) -> Known {
        let both = |(slot, a): (&usize, &Fact)| other.0.get(slot).map(|b| (*slot, a.or(b)));
        Known(self.0.iter().filter_map(both).collect())
    }

    /// What an expression can be. It has not been worked out by this point, so
    /// nothing in it may have happened yet.
    fn fact(&self, e: &Expr) -> Fact {
        if e.ty != Type::Int {
            return Fact::any();
        }
        match &e.kind {
            ExprKind::Int(n) => Fact::between(*n as i128, *n as i128),
            ExprKind::Local { slot, .. } => self.of(*slot),
            ExprKind::Choose(_, a, b) => self.fact(a).or(&self.fact(b)),
            ExprKind::Len(list) => {
                let mut fact = Fact::between(0, LONGEST);
                if let Type::List(_) = list.ty {
                    fact.below.extend(place(list).map(|p| (p, 0)));
                }
                fact
            }
            ExprKind::Runtime("rt_str_len", ..) => Fact::between(0, LONGEST),
            ExprKind::Neg(a) => {
                let a = self.fact(a);
                Fact::between(-a.high, -a.low).fitted()
            }
            ExprKind::Pick { max, a, b } => {
                let (a, b) = (self.fact(a), self.fact(b));
                if *max {
                    Fact { low: a.low.max(b.low), ..a.or(&b) }
                } else {
                    let mut both = a.clone();
                    both.and(&b);
                    Fact { low: a.low.min(b.low), ..both }
                }
            }
            ExprKind::Binary(op, a, b) => self.math(*op, &self.fact(a), &self.fact(b)).fitted(),
            _ => Fact::any(),
        }
    }

    /// The result before it is checked to fit, so it can be outside an int.
    fn math(&self, op: BinOp, a: &Fact, b: &Fact) -> Fact {
        match op {
            BinOp::Add => {
                // len(xs) + something below 1 is still at most len(xs).
                let mut fact = a.plus(b.high);
                fact.and(&b.plus(a.high));
                Fact { low: a.low + b.low, ..fact }
            }
            BinOp::Sub => Fact { below: a.plus(-b.low).below, ..Fact::between(a.low - b.high, a.high - b.low) },
            BinOp::Mul => {
                let ends = [a.low * b.low, a.low * b.high, a.high * b.low, a.high * b.high];
                Fact::between(*ends.iter().min().unwrap(), *ends.iter().max().unwrap())
            }
            // The result has the sign of the divisor and is closer to 0 than it.
            // Dividing by 0 stops the program, so there is no result then.
            BinOp::Mod if b.low >= 0 => {
                let mut fact = Fact { low: 0, ..b.plus(-1) };
                if a.low >= 0 {
                    // It is also at most what was divided.
                    fact.and(&Fact { low: 0, ..a.clone() });
                }
                fact
            }
            BinOp::BitAnd if a.low >= 0 || b.low >= 0 => {
                // It has no bits that the one without a minus doesn't have.
                let (mut fact, other) = if a.low >= 0 { (a.clone(), b) } else { (b.clone(), a) };
                if other.low >= 0 {
                    fact.and(other);
                }
                Fact { low: 0, ..fact }
            }
            // Shifting by less than 0 stops the program.
            BinOp::Right if a.low >= 0 => Fact { low: 0, ..a.clone() },
            BinOp::FloorDiv if b.low >= 0 && a.low >= 0 => Fact { low: 0, high: a.high / b.low.max(1), below: a.below.clone() },
            _ => Fact::any(),
        }
    }

    /// Add what follows from a condition being true, or being false.
    fn learn(&mut self, cond: &Expr, truth: bool) {
        match (&cond.kind, truth) {
            (ExprKind::Not(inner), _) => self.learn(inner, !truth),
            (ExprKind::And(a, b), true) | (ExprKind::Or(a, b), false) => {
                self.learn(a, truth);
                self.learn(b, truth);
            }
            (ExprKind::Binary(op, a, b), _) if a.ty == Type::Int => {
                let op = match (op, truth) {
                    (op, true) => *op,
                    (BinOp::Lt, _) => BinOp::Ge,
                    (BinOp::Le, _) => BinOp::Gt,
                    (BinOp::Gt, _) => BinOp::Le,
                    (BinOp::Ge, _) => BinOp::Lt,
                    (BinOp::Eq, _) => BinOp::Ne,
                    (BinOp::Ne, _) => BinOp::Eq,
                    _ => return,
                };
                match op {
                    BinOp::Lt => self.at_most(a, b, -1),
                    BinOp::Le => self.at_most(a, b, 0),
                    BinOp::Gt => self.at_most(b, a, -1),
                    BinOp::Ge => self.at_most(b, a, 0),
                    BinOp::Eq => {
                        self.at_most(a, b, 0);
                        self.at_most(b, a, 0);
                    }
                    BinOp::Ne => {
                        self.not_equal(a, b);
                        self.not_equal(b, a);
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    /// a <= b + by
    fn at_most(&mut self, a: &Expr, b: &Expr, by: i128) {
        let (fact_a, fact_b) = (self.fact(a), self.fact(b));
        if let ExprKind::Local { slot, .. } = a.kind {
            let mut fact = fact_a.clone();
            fact.and(&Fact { low: LOWEST, ..fact_b.plus(by) });
            self.0.insert(slot, fact);
        }
        if let ExprKind::Local { slot, .. } = b.kind {
            let mut fact = self.of(slot);
            fact.low = fact.low.max(fact_a.low - by);
            self.0.insert(slot, fact);
        }
    }

    fn not_equal(&mut self, a: &Expr, b: &Expr) {
        let (ExprKind::Local { slot, .. }, ExprKind::Int(n)) = (&a.kind, &b.kind) else { return };
        let mut fact = self.of(*slot);
        let n = *n as i128;
        fact.low += i128::from(fact.low == n);
        fact.high -= i128::from(fact.high == n);
        self.0.insert(*slot, fact);
    }

    /// What is still true at the top of a loop, whichever time round it is.
    fn at_top(&self, body: &[Stmt], cond: Option<&Expr>) -> Known {
        let mut known = self.clone();
        if let Some(cond) = cond {
            known.after_pops(cond);
        }
        // How each local changes: (it can go down, it can go up)
        let mut moves: HashMap<usize, (bool, bool)> = HashMap::new();
        each_stmt(body, &mut |stmt| {
            for e in stmt.exprs() {
                known.after_pops(e);
            }
            let (slot, (down, up)) = match &stmt.kind {
                StmtKind::Assign(slot, value) => (*slot, steps(*slot, value)),
                StmtKind::Range { slot, .. } => (*slot, (true, true)),
                StmtKind::For(l) => {
                    l.slots.iter().for_each(|(slot, _)| {
                        moves.insert(*slot, (true, true));
                    });
                    return;
                }
                StmtKind::Parallel(p) => {
                    p.results().for_each(|slot| {
                        known.forget_lengths(|(s, _)| *s == slot);
                        moves.insert(slot, (true, true));
                    });
                    return;
                }
                StmtKind::Set(target, _) => return known.after_set(target),
                _ => return,
            };
            known.forget_lengths(|(s, _)| *s == slot);
            let all = moves.entry(slot).or_default();
            *all = (all.0 | down, all.1 | up);
        });
        for (slot, (down, up)) in moves {
            if let Some(fact) = known.0.get_mut(&slot) {
                if down {
                    fact.low = LOWEST;
                }
                if up {
                    fact.high = HIGHEST;
                    fact.below.clear();
                }
            }
        }
        known
    }
}

/// Whether giving a local this value can make it smaller, and larger. Most
/// counters only ever go one way: i = i + 1.
fn steps(slot: usize, value: &Expr) -> (bool, bool) {
    if let ExprKind::Binary(op @ (BinOp::Add | BinOp::Sub), a, b) = &value.kind {
        if let (ExprKind::Local { slot: from, .. }, ExprKind::Int(by)) = (&a.kind, &b.kind) {
            if *from == slot {
                let up = (*op == BinOp::Add) == (*by >= 0);
                return (!up, up);
            }
        }
    }
    (true, true)
}

struct Optimizer<'a> {
    func: &'a Func,
}

impl Optimizer<'_> {
    /// Mark what is certain in an expression, in the order it is worked out.
    fn expr(&self, e: &mut Expr, known: &mut Known) {
        let is_and = matches!(e.kind, ExprKind::And(..));
        if let ExprKind::And(a, b) | ExprKind::Or(a, b) = &mut e.kind {
            self.expr(a, known);
            // The right side is only worked out if the left one did not decide it.
            let mut right = known.clone();
            if !a.pops() {
                right.learn(a, is_and);
            }
            self.expr(b, &mut right);
            known.after_pops(b);
            return;
        }
        if let ExprKind::Choose(cond, a, b) = &mut e.kind {
            self.expr(cond, known);
            let (mut yes, mut no) = (known.clone(), known.clone());
            if !cond.pops() {
                yes.learn(cond, true);
                no.learn(cond, false);
            }
            self.expr(a, &mut yes);
            self.expr(b, &mut no);
            known.after_pops(a);
            known.after_pops(b);
            return;
        }
        for part in e.parts_mut() {
            self.expr(part, known);
        }
        // With an item taken off somewhere inside, the parts were worked out at
        // different moments, and what is known now may not fit all of them.
        if e.pops() {
            if let ExprKind::Pop(list, _) = &e.kind {
                if let Some(root) = list.root() {
                    known.forget_lengths(|(slot, _)| *slot == root);
                }
            }
            return;
        }
        match &e.kind {
            ExprKind::Index(list, at) if matches!(list.ty, Type::List(_)) => {
                let Some(place) = place(list) else { return };
                let fact = known.fact(at);
                e.proof.fits = fact.inside(&place);
                // The program only goes on if this position was inside.
                if let (ExprKind::Local { slot, .. }, true) = (&at.kind, fact.low >= 0) {
                    let mut fact = fact;
                    fact.and(&Fact { below: vec![(place, -1)], ..Fact::any() });
                    known.0.insert(*slot, fact);
                }
            }
            ExprKind::Neg(a) if e.ty == Type::Int => e.proof.fits = known.fact(a).low > LOWEST,
            ExprKind::Binary(op, a, b) if a.ty == Type::Int => {
                let (a, b) = (known.fact(a), known.fact(b));
                match op {
                    BinOp::Add | BinOp::Sub | BinOp::Mul => {
                        let result = known.math(*op, &a, &b);
                        e.proof.fits = result.low >= LOWEST && result.high <= HIGHEST;
                    }
                    BinOp::FloorDiv | BinOp::Mod => {
                        e.proof.fits = b.low >= 1;
                        e.proof.not_negative = b.low >= 1 && a.low >= 0;
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    /// Goes through statements in order. `None` means this point is never reached.
    fn block(&self, body: &mut [Stmt], mut known: Option<Known>) -> Option<Known> {
        for stmt in body {
            // Code that is never reached is left as it is.
            known = self.stmt(stmt, known?);
        }
        known
    }

    fn stmt(&self, stmt: &mut Stmt, mut known: Known) -> Option<Known> {
        match &mut stmt.kind {
            StmtKind::Assign(slot, value) => {
                self.expr(value, &mut known);
                let fact = if value.pops() { Fact::any() } else { known.fact(value) };
                known.assign(*slot, fact);
            }
            StmtKind::Set(target, value) => {
                self.expr(value, &mut known);
                self.expr(target, &mut known);
                known.after_set(target);
            }
            StmtKind::Add(list, value) => {
                self.expr(value, &mut known);
                self.expr(list, &mut known);
            }
            StmtKind::Insert(list, at, value) => {
                self.expr(value, &mut known);
                self.expr(at, &mut known);
                self.expr(list, &mut known);
            }
            StmtKind::If(cond, then, other) => {
                self.expr(cond, &mut known);
                let (mut yes, mut no) = (known.clone(), known);
                if !cond.pops() {
                    yes.learn(cond, true);
                    no.learn(cond, false);
                }
                return match (self.block(then, Some(yes)), self.block(other, Some(no))) {
                    (Some(a), Some(b)) => Some(a.or(&b)),
                    (a, b) => a.or(b),
                };
            }
            StmtKind::While(cond, body) => {
                let always = known.at_top(body, Some(cond));
                let mut top = always.clone();
                self.expr(cond, &mut top);
                let mut inside = top.clone();
                if !cond.pops() {
                    inside.learn(cond, true);
                }
                let mut left_early = false;
                each_stmt(body, &mut |s| left_early |= matches!(s.kind, StmtKind::Break));
                self.block(body, Some(inside));
                // After a "break" the condition was true some time ago, and what
                // it showed may have changed since.
                if left_early {
                    return Some(always);
                }
                if !cond.pops() {
                    top.learn(cond, false);
                }
                return Some(top);
            }
            StmtKind::Range { slot, start, end, step, body } => {
                self.expr(start, &mut known);
                self.expr(end, &mut known);
                step.iter_mut().for_each(|step| self.expr(step, &mut known));
                let any_pops = start.pops() || end.pops() || step.as_ref().is_some_and(Expr::pops);
                let of = |e: &Expr| if any_pops { Fact::any() } else { known.fact(e) };
                let (first, last) = (of(start), of(end));
                let step = step.as_ref().map_or(Fact::between(1, 1), of);
                // A step of 0 stops the program before the first time round.
                let inside = if step.low >= 0 {
                    Fact { low: first.low, ..last.plus(-1) }
                } else if step.high <= 0 {
                    Fact { low: last.low + 1, ..first }
                } else {
                    Fact::any()
                };
                known.0.insert(*slot, inside.fitted());
                // The loop sets the counter itself each time, so what the body
                // does to it does not matter, but what it does to lists does.
                let counter = known.0[slot].clone();
                let mut top = known.at_top(body, None);
                let mut kept = counter;
                kept.below.retain(|b| top.lengths_kept(b, body));
                top.0.insert(*slot, kept);
                self.block(body, Some(top.clone()));
                top.0.remove(slot);
                return Some(top);
            }
            StmtKind::For(l) => {
                self.expr(&mut l.over, &mut known);
                for (slot, _) in &l.slots {
                    known.assign(*slot, Fact::any());
                }
                let mut top = known.at_top(&l.body, None);
                let position = l.slots.iter().find(|(_, part)| *part == Part::Position).map(|(slot, _)| *slot);
                if let Some(slot) = position {
                    // The loop sets it itself each time, as in `Range`.
                    let mut fact = Fact::between(0, LONGEST);
                    fact.below.extend(place(&l.over).map(|p| (p, -1)));
                    fact.below.retain(|b| !l.own_list && top.lengths_kept(b, &l.body));
                    top.0.insert(slot, fact);
                }
                self.block(&mut l.body, Some(top.clone()));
                position.map(|slot| top.0.remove(&slot));
                return Some(top);
            }
            StmtKind::Try(t) => {
                // The lines may stop anywhere. What holds however often they
                // run holds after each one of them.
                let failed = known.at_top(&t.body, None);
                return match (self.block(&mut t.body, Some(known)), self.block(&mut t.handler, Some(failed))) {
                    (Some(a), Some(b)) => Some(a.or(&b)),
                    (a, b) => a.or(b),
                };
            }
            StmtKind::Return(value) => {
                if let Some(value) = value {
                    self.expr(value, &mut known);
                }
                return None;
            }
            StmtKind::Parallel(_) => {
                for expr in stmt.exprs_mut() {
                    self.expr(expr, &mut known);
                }
                let StmtKind::Parallel(p) = &stmt.kind else { unreachable!("looked at above") };
                p.results().for_each(|slot| known.assign(slot, Fact::any()));
            }
            StmtKind::Break | StmtKind::Continue => return None,
            StmtKind::Expr(value) | StmtKind::Share(_, value) => self.expr(value, &mut known),
            StmtKind::Print(items, end) => {
                for item in items.iter_mut().chain(end) {
                    self.expr(item, &mut known);
                }
            }
            StmtKind::Tests | StmtKind::Nothing => {}
        }
        debug_assert!(known.0.keys().all(|slot| *slot < self.func.locals.len()));
        Some(known)
    }
}

impl Known {
    /// Whether a list keeps at least its length all through a loop's body.
    fn lengths_kept(&self, below: &(Place, i128), body: &[Stmt]) -> bool {
        let mut probe = Known::default();
        probe.0.insert(usize::MAX, Fact { below: vec![below.clone()], ..Fact::any() });
        !probe.at_top(body, None).0[&usize::MAX].below.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Which positions and sums in a program still need a check, as (line, "position" or "math").
    fn checked(source: &str) -> Vec<(usize, &'static str)> {
        let parsed = crate::parser::parse(crate::lexer::lex(source, 0).unwrap()).unwrap();
        let mut program = crate::check::check(&parsed, false).unwrap();
        crate::own::analyze(&mut program);
        optimize(&mut program);
        let mut found = Vec::new();
        for f in program.funcs.iter().chain([&program.main]) {
            each_stmt(&f.body, &mut |s| {
                for e in s.exprs() {
                    e.visit(&mut |e| match &e.kind {
                        _ if e.proof.fits => {}
                        ExprKind::Index(list, _) if list.ty != Type::Str => found.push((e.line, "position")),
                        ExprKind::Binary(op, a, _) if a.ty == Type::Int && e.ty == Type::Int => {
                            let _ = op;
                            found.push((e.line, "math"));
                        }
                        _ => {}
                    });
                }
            });
        }
        found.sort_unstable();
        found.dedup();
        found
    }

    /// The most lengths that are remembered for one number at the end of a program.
    fn most_lengths(source: &str) -> usize {
        at_the_end(source).iter().map(|fact| fact.below.len()).max().unwrap()
    }

    /// What is known about each number at the end of a program.
    fn at_the_end(source: &str) -> Vec<Fact> {
        let parsed = crate::parser::parse(crate::lexer::lex(source, 0).unwrap()).unwrap();
        let mut program = crate::check::check(&parsed, false).unwrap();
        crate::own::analyze(&mut program);
        let mut body = std::mem::take(&mut program.main.body);
        let known = Optimizer { func: &program.main }.block(&mut body, Some(Known::default())).unwrap();
        known.0.values().cloned().collect()
    }

    #[test]
    fn adding_numbers_remembers_each_list_once() {
        // Remembering it twice doubles the work with every line, until the build never ends.
        let twice = "n = n + n\n".repeat(8);
        assert_eq!(most_lengths(&format!("xs = [1, 2]\nn = len(xs)\n{twice}")), 1);
        let mixed = "h = h + h % 7 + h\n".repeat(4);
        assert_eq!(most_lengths(&format!("xs = [1, 2]\nys = [3]\nh = len(xs) + len(ys)\n{mixed}")), 2);
    }

    #[test]
    fn a_sum_keeps_the_closest_limit() {
        // Both sides say something about the same list, and the second says more.
        assert_eq!(checked("xs = [1, 2]\ni = 0\nfor k in range(len(xs)):\n    i = min(0, k) + k\n    print(xs[i])\n"), []);
        assert_eq!(checked("xs = [1, 2]\ni = 0\nfor k in range(len(xs)):\n    i = k + min(0, k)\n    print(xs[i])\n"), []);
    }

    #[test]
    fn a_sum_that_can_go_past_either_end_is_checked() {
        assert_eq!(checked("xs = [1, 2]\nfor i in range(len(xs)):\n    print(xs[i + -1])\n"), [(3, "position")]);
        let after = "func f(xs is list[int], n is int):\n    for i in range(len(xs)):\n        print(xs[i + n % 2])\n";
        assert_eq!(checked(after), [(3, "position")]);
    }

    #[test]
    fn a_number_that_only_grows_stays_within_an_int() {
        // The program stops long before the end, but the compiler still reads every line.
        for grow in ["n = n * n\n", "n = n + n\n", "n = -n - 9 - n * n\n"] {
            let facts = at_the_end(&format!("n = 3\n{}", grow.repeat(130)));
            assert!(facts.iter().all(|f| f.low >= LOWEST && f.low <= HIGHEST && f.high >= LOWEST && f.high <= HIGHEST), "{grow}{facts:?}");
        }
    }

    #[test]
    fn going_through_a_list_needs_no_checks() {
        assert_eq!(checked("xs = [1, 2]\nfor i in range(len(xs)):\n    print(xs[i])\n    xs[i] = 5\n"), []);
        assert_eq!(checked("xs = [1, 2]\ni = 0\nwhile i < len(xs):\n    print(xs[i])\n    i += 1\n"), []);
        assert_eq!(checked("xs = [1, 2]\ni = len(xs) - 1\nwhile i >= 0:\n    print(xs[i])\n    i -= 1\n"), []);
    }

    #[test]
    fn neighbours_in_a_shrinking_range_need_no_checks() {
        let sort = "func f(xs is list[int]):\n    for i in range(len(xs)):\n        for j in range(1, len(xs) - i):\n            if xs[j - 1] > xs[j]:\n                a = xs[j]\n                xs[j] = xs[j - 1]\n                xs[j - 1] = a\n    return xs\n";
        assert_eq!(checked(sort), []);
    }

    #[test]
    fn a_list_that_may_get_shorter_keeps_its_checks() {
        assert_eq!(checked("xs = [1, 2]\nfor i in range(len(xs)):\n    print(xs[i])\n    xs.pop()\n"), [(3, "position")]);
        assert_eq!(checked("xs = [1, 2]\nfor i in range(len(xs)):\n    print(xs[i])\n    xs = [1]\n"), [(3, "position")]);
        assert_eq!(checked("xs = [1, 2]\nfor i in range(len(xs)):\n    print(xs[i])\n    xs.add(1)\n"), []);
    }

    #[test]
    fn one_too_far_keeps_its_check() {
        assert_eq!(checked("xs = [1, 2]\nfor i in range(len(xs) + 1):\n    print(xs[i])\n"), [(3, "position")]);
        assert_eq!(checked("xs = [1, 2]\nfor i in range(len(xs)):\n    print(xs[i - 1], xs[i + 1])\n"), [(3, "position")]);
    }

    #[test]
    fn what_a_condition_said_is_forgotten_after_a_break() {
        let code = "xs = [1, 2]\ni = 0\nwhile xs[i] < 5:\n    i += 1\n    break\nprint(xs[i])\n";
        assert_eq!(checked(code), [(3, "position"), (4, "math"), (6, "position")]);
    }

    #[test]
    fn a_counter_below_something_cannot_get_too_big() {
        assert_eq!(checked("func f(n is int):\n    i = 0\n    while i < n:\n        i += 1\n    return i\n"), []);
        assert_eq!(checked("func f(n is int):\n    return n + 1\n"), [(2, "math")]);
    }

    #[test]
    fn a_remainder_is_a_position() {
        assert_eq!(checked("func f(xs is list[int], n is int):\n    if len(xs) > 0:\n        return xs[n % len(xs)]\n    return 0\n"), [(3, "math")]);
    }
}
