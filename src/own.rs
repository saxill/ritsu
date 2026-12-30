//! Decides who owns each value, so that the user never has to say.
//!
//! Every value on the heap has one owner. Reading a variable only looks at its
//! value. Where a value has to be kept (stored, returned, given a new name), it
//! is handed over if the variable is not read again, and copied if it is.
//! Values are freed as soon as nothing can read them any more.
//!
//! The lines of a "try" can stop anywhere, and what is around them goes on. So
//! a variable that is also used outside keeps its value in there: it is never
//! handed over or freed until the "try" is done.

use std::collections::{HashMap, HashSet};

use crate::typed::{Expr, ExprKind, For, Func, Program, Stmt, StmtKind, each_stmt, each_stmt_mut};

type Slots = HashSet<usize>;

pub fn analyze(program: &mut Program) {
    for f in program.funcs.iter_mut().chain([&mut program.main]) {
        let mut assigned = Slots::new();
        each_stmt(&f.body, &mut |s| {
            if let StmtKind::Assign(slot, _) = &s.kind {
                assigned.insert(*slot);
            }
        });
        f.owned = vec![true; f.locals.len()];
        f.owned[..f.params].fill(false);
        // A loop variable looks at the item in the list unless it is given another value.
        each_stmt(&f.body, &mut |s| {
            if let StmtKind::For(l) = &s.kind {
                l.slots.iter().for_each(|(slot, _)| f.owned[*slot] = assigned.contains(slot));
            }
        });
        let changed = changed(&f.body);
        for slot in 0..f.params {
            f.owned[slot] = changed.contains(&slot);
        }
        each_stmt_mut(&mut f.body, &mut |s| {
            if let StmtKind::For(l) = &mut s.kind {
                let inside = self::changed(&l.body);
                l.own_list = !l.over.is_fixed() && l.over.root().is_none_or(|root| inside.contains(&root));
            }
        });
    }
    // An input that a function keeps is best handed to it. Whether it keeps one
    // can depend on the functions it calls, so repeat until nothing changes.
    loop {
        let modes: Vec<Vec<bool>> = program.funcs.iter().map(|f| f.owned.clone()).collect();
        let mut more = false;
        for f in &mut program.funcs {
            for slot in kept(f, &modes) {
                if slot < f.params && !f.owned[slot] {
                    f.owned[slot] = true;
                    more = true;
                }
            }
        }
        if !more {
            break;
        }
    }
    for f in program.funcs.iter_mut().chain([&mut program.main]) {
        find_homes(f);
        let mut body = std::mem::take(&mut f.body);
        Flow { func: f, views: HashMap::new(), loops: Vec::new(), inside: 0 }.block(&mut body, &Slots::new());
        f.body = body;
    }
}

/// Number every "try", and find out which variables belong to its lines alone.
fn find_homes(f: &mut Func) {
    let mut homes = Homes { of: vec![None; f.locals.len()], outside: vec![0] };
    homes.of[..f.params].fill(Some(0));
    homes.block(&mut f.body, 0);
    f.homes = homes.of.iter().map(|home| home.unwrap_or(0)).collect();
    let (of, outside) = (&f.homes, &homes.outside);
    each_stmt_mut(&mut f.body, &mut |s| {
        if let StmtKind::Try(t) = &mut s.kind {
            let mut used: Vec<usize> = t.body.iter().flat_map(touched).filter(|slot| is_around(outside, of[*slot], t.id)).collect();
            used.sort_unstable();
            used.dedup();
            t.shared = used;
        }
    });
}

/// Whether one "try" is outside another.
fn is_around(outside: &[usize], outer: usize, mut inner: usize) -> bool {
    while inner != 0 {
        inner = outside[inner];
        if inner == outer {
            return true;
        }
    }
    false
}

struct Homes {
    of: Vec<Option<usize>>,
    /// For each "try", the one it is in.
    outside: Vec<usize>,
}

impl Homes {
    fn block(&mut self, body: &mut [Stmt], here: usize) {
        for stmt in body {
            touches(stmt, &mut |slot| {
                let mut home = self.of[slot].unwrap_or(here);
                while home != here && !is_around(&self.outside, home, here) {
                    home = self.outside[home];
                }
                self.of[slot] = Some(home);
            });
            if let StmtKind::Try(t) = &mut stmt.kind {
                t.id = self.outside.len();
                self.outside.push(here);
                self.block(&mut t.body, t.id);
                self.block(&mut t.handler, here);
                continue;
            }
            for body in stmt.bodies_mut() {
                self.block(body, here);
            }
        }
    }
}

/// The locals that are given a new value or changed in place.
fn changed(body: &[Stmt]) -> Slots {
    let mut out = Slots::new();
    each_stmt(body, &mut |s| {
        match &s.kind {
            StmtKind::Assign(slot, _) => {
                out.insert(*slot);
            }
            StmtKind::Set(place, _) | StmtKind::Add(place, _) | StmtKind::Insert(place, ..) => out.extend(place.root()),
            _ => {}
        }
        for e in s.exprs() {
            e.visit(&mut |e| {
                if let ExprKind::Pop(list, _) = &e.kind {
                    out.extend(list.root());
                }
            });
        }
    });
    out
}

/// The locals whose whole value is stored, returned or given to a function that keeps it.
fn kept(f: &Func, modes: &[Vec<bool>]) -> Slots {
    let mut out = Slots::new();
    let mut keep = |e: &Expr| {
        if let ExprKind::Local { slot, .. } = &e.kind {
            out.insert(*slot);
        }
    };
    sure_to_run(&f.body, &mut |s| {
        match &s.kind {
            StmtKind::Assign(_, v) | StmtKind::Set(_, v) | StmtKind::Add(_, v) | StmtKind::Insert(_, _, v) | StmtKind::Return(Some(v)) => keep(v),
            StmtKind::For(For { over, own_list: true, .. }) => keep(over),
            _ => {}
        }
        for e in s.exprs() {
            e.visit(&mut |e| match &e.kind {
                ExprKind::List(items) | ExprKind::Dict(items) | ExprKind::Record(items) => items.iter().for_each(&mut keep),
                ExprKind::Choose(_, a, b) => [a, b].into_iter().for_each(|e| keep(e)),
                ExprKind::Get(_, _, other) => keep(other),
                // Joining uses up the first list.
                ExprKind::Binary(_, a, _) if matches!(e.ty, crate::typed::Type::List(_)) => keep(a),
                ExprKind::Call(index, args) => {
                    args.iter().zip(&modes[*index]).filter(|(_, owned)| **owned).for_each(|(arg, _)| keep(arg));
                }
                _ => {}
            });
        }
    });
    out
}

/// Every statement but those that a "try" may stop. Nothing is handed over there.
fn sure_to_run(body: &[Stmt], f: &mut impl FnMut(&Stmt)) {
    for stmt in body {
        f(stmt);
        match &stmt.kind {
            StmtKind::Try(t) => sure_to_run(&t.handler, f),
            _ => stmt.bodies().into_iter().for_each(|body| sure_to_run(body, f)),
        }
    }
}

/// Walks backwards through a function, knowing at each point which locals can
/// still be read later.
struct Flow<'a> {
    func: &'a Func,
    /// A loop variable that looks into a list, and the local that list belongs to.
    views: HashMap<usize, usize>,
    /// What is read after a "break" and after a "continue", for each loop.
    loops: Vec<(Slots, Slots)>,
    /// The "try" whose lines these are, or 0.
    inside: usize,
}

impl Flow<'_> {
    /// Reading a view also reads what it looks into.
    fn read(&self, slot: usize, live: &mut Slots) {
        let mut next = Some(slot);
        while let Some(slot) = next {
            live.insert(slot);
            next = self.views.get(&slot).copied();
        }
    }

    fn expr(&self, expr: &mut Expr, live: &mut Slots) {
        match &mut expr.kind {
            ExprKind::Local { slot, last } => {
                *last = !live.contains(slot) && self.func.homes[*slot] == self.inside;
                self.read(*slot, live);
            }
            // The right side may not run at all.
            ExprKind::And(a, b) | ExprKind::Or(a, b) => {
                let after = live.clone();
                self.expr(b, live);
                live.extend(after);
                self.expr(a, live);
            }
            // Only one side runs.
            ExprKind::Choose(cond, a, b) => {
                let mut other = live.clone();
                self.expr(b, &mut other);
                self.expr(a, live);
                live.extend(other);
                self.expr(cond, live);
            }
            _ => {
                for part in expr.parts_mut().into_iter().rev() {
                    self.expr(part, live);
                }
            }
        }
    }

    fn block(&mut self, body: &mut [Stmt], after: &Slots) -> Slots {
        let mut live = after.clone();
        for stmt in body.iter_mut().rev() {
            live = self.stmt(stmt, &live);
        }
        live
    }

    /// Go round a loop until what is read at its top stops growing.
    fn around(
        &mut self,
        body: &mut [Stmt],
        after: &Slots,
        mut top: Slots,
        mut head: impl FnMut(&Self, &mut Slots),
    ) -> Slots {
        loop {
            self.loops.push((after.clone(), top.clone()));
            let mut live = self.block(body, &top);
            self.loops.pop();
            head(self, &mut live);
            if live.is_subset(&top) {
                return top;
            }
            top.extend(live);
        }
    }

    fn stmt(&mut self, stmt: &mut Stmt, after: &Slots) -> Slots {
        let mut live = after.clone();
        match &mut stmt.kind {
            StmtKind::Assign(slot, value) => {
                live.remove(slot);
                self.expr(value, &mut live);
            }
            StmtKind::Set(place, value) | StmtKind::Add(place, value) => {
                self.expr(place, &mut live);
                self.expr(value, &mut live);
            }
            StmtKind::Insert(list, at, value) => {
                self.expr(list, &mut live);
                self.expr(at, &mut live);
                self.expr(value, &mut live);
            }
            StmtKind::If(cond, then, other) => {
                live = self.block(then, after);
                live.extend(self.block(other, after));
                self.expr(cond, &mut live);
            }
            StmtKind::While(cond, body) => {
                live = self.around(body, after, after.clone(), |flow, live| flow.expr(cond, live));
            }
            StmtKind::For(l) => {
                let slots: Vec<usize> = l.slots.iter().map(|(slot, _)| *slot).collect();
                let mut top = after.clone();
                if let (false, Some(root)) = (l.own_list, l.over.root()) {
                    let looks = |slot: &&usize| !self.func.owned[**slot] && self.func.locals[**slot].on_heap();
                    let views: Vec<usize> = slots.iter().filter(looks).copied().collect();
                    self.views.extend(views.into_iter().map(|slot| (slot, root)));
                    self.read(root, &mut top);
                }
                live = self.around(&mut l.body, after, top, |_, live| live.retain(|slot| !slots.contains(slot)));
                self.expr(&mut l.over, &mut live);
            }
            StmtKind::Range { slot, start, end, step, body } => {
                live = self.around(body, after, after.clone(), |_, live| {
                    live.remove(slot);
                });
                step.iter_mut().for_each(|step| self.expr(step, &mut live));
                self.expr(end, &mut live);
                self.expr(start, &mut live);
            }
            StmtKind::Try(t) => {
                let mut failed = self.block(&mut t.handler, after);
                if let Some(why) = &t.why {
                    failed.remove(why);
                }
                let outside = std::mem::replace(&mut self.inside, t.id);
                live = self.block(&mut t.body, after);
                self.inside = outside;
                live.extend(failed);
            }
            StmtKind::Parallel(_) => {
                let StmtKind::Parallel(p) = &stmt.kind else { unreachable!() };
                live.retain(|slot| !p.results().any(|made| made == *slot));
                for expr in stmt.exprs_mut().into_iter().rev() {
                    self.expr(expr, &mut live);
                }
            }
            StmtKind::Break => return self.loops.last().unwrap().0.clone(),
            StmtKind::Continue => return self.loops.last().unwrap().1.clone(),
            StmtKind::Return(value) => {
                live.clear();
                if let Some(value) = value {
                    self.expr(value, &mut live);
                    // Nothing can fail between this and the end of the function.
                    if let ExprKind::Local { last, .. } = &mut value.kind {
                        *last = true;
                    }
                }
                return live;
            }
            StmtKind::Tests | StmtKind::Nothing => {}
            StmtKind::Expr(value) | StmtKind::Share(_, value) => self.expr(value, &mut live),
            StmtKind::Print(items, end) => {
                for item in items.iter_mut().chain(end).rev() {
                    self.expr(item, &mut live);
                }
            }
        }
        let mut touched: Vec<usize> = touched(stmt)
            .into_iter()
            .filter(|s| self.func.homes[*s] == self.inside)
            .filter(|s| self.func.owned[*s] && self.func.locals[*s].on_heap() && !after.contains(s))
            .collect();
        touched.sort_unstable();
        stmt.drops = touched;
        live
    }
}

/// Every local a statement reads or gives a value to, including inside it.
fn touched(stmt: &Stmt) -> Slots {
    let mut out = Slots::new();
    each_stmt(std::slice::from_ref(stmt), &mut |s| {
        touches(s, &mut |slot| {
            out.insert(slot);
        });
    });
    out
}

/// The same without the statements inside it.
fn touches(stmt: &Stmt, found: &mut impl FnMut(usize)) {
    match &stmt.kind {
        StmtKind::Assign(slot, _) | StmtKind::Range { slot, .. } => found(*slot),
        StmtKind::For(l) => l.slots.iter().map(|(slot, _)| *slot).chain([l.holder]).for_each(&mut *found),
        StmtKind::Try(t) => t.why.iter().for_each(|slot| found(*slot)),
        StmtKind::Parallel(p) => p.results().for_each(&mut *found),
        _ => {}
    }
    for e in stmt.exprs() {
        e.visit(&mut |e| {
            if let ExprKind::Local { slot, .. } = &e.kind {
                found(*slot);
            }
        });
    }
}
