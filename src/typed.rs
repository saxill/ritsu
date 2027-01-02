/// The program after type checking: every value has a known type and every
/// name has been turned into a slot number. This is what code is made from.
use std::collections::HashMap;

pub use crate::ast::{BinOp, Look, Type};

#[derive(Debug)]
pub struct Expr {
    pub ty: Type,
    pub line: usize,
    pub kind: ExprKind,
    pub proof: Proof,
}

/// Filled in by opt.rs: what is certain about an expression, so that no code
/// has to check it.
#[derive(Debug, Clone, Copy, Default)]
pub struct Proof {
    /// A position is inside its list and not negative, the result of adding
    /// and such fits in an int, or a divisor is above 0.
    pub fits: bool,
    /// For "//" and "%": neither side is negative.
    pub not_negative: bool,
}

#[derive(Debug)]
pub enum ExprKind {
    Int(i64),
    Float(f64),
    Bool(bool),
    Str(String),
    /// `last` is filled in by own.rs: nothing reads this slot's value after this.
    Local { slot: usize, last: bool },
    Neg(Box<Expr>),
    Not(Box<Expr>),
    /// Both sides already have the same type.
    Binary(BinOp, Box<Expr>, Box<Expr>),
    And(Box<Expr>, Box<Expr>),
    Or(Box<Expr>, Box<Expr>),
    Call(usize, Vec<Expr>),
    Convert(Box<Expr>),
    List(Vec<Expr>),
    /// A key, its value, the next key, its value, and so on.
    Dict(Vec<Expr>),
    /// f"..."
    Mixed(Vec<(Expr, Look)>),
    /// cond, what it is if that is true, what it is if not
    Choose(Box<Expr>, Box<Expr>, Box<Expr>),
    /// dict, key, what it is if the key is not there
    Get(Box<Expr>, Box<Expr>, Box<Expr>),
    /// A value of the user's own type, one part per field.
    Record(Vec<Expr>),
    Field(Box<Expr>, usize),
    /// An item of a list, a letter of a text, or what a key of a dict leads to.
    Index(Box<Expr>, Box<Expr>),
    Len(Box<Expr>),
    /// One item of a list. The largest or smallest is compared by a field if given.
    Best { list: Box<Expr>, field: Option<usize>, by: Best },
    /// The larger or smaller of two numbers.
    Pick { max: bool, a: Box<Expr>, b: Box<Expr> },
    Sort(Box<Expr>, Option<usize>),
    /// The same items in another order, which the runtime function makes.
    Rearrange(Box<Expr>, &'static str),
    /// The last item of a list, or what is at a position or key.
    Pop(Box<Expr>, Option<Box<Expr>>),
    /// Go on with a conversation: where it is kept, what to ask, and the agent.
    Ask { talk: Box<Expr>, question: Box<Expr>, agent: Box<Expr> },
    /// item, list
    In(Box<Expr>, Box<Expr>),
    /// A runtime function that only reads its inputs. The flag adds the line number.
    Runtime(&'static str, Vec<Expr>, bool),
    /// The description of one of the program's agents, for the runtime, and
    /// the type its answer has to have if that is not text.
    Agent(usize, Option<Type>),
    /// The description of a type, for the runtime.
    Kind(Type),
    /// A value that is the same all the time, which every function can read.
    Constant(usize),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Best {
    Largest,
    Smallest,
    Random,
}

#[derive(Debug)]
pub struct Stmt {
    pub kind: StmtKind,
    pub line: usize,
    pub col: usize,
    /// Filled in by own.rs: slots to free once this statement is done.
    pub drops: Vec<usize>,
}

#[derive(Debug)]
pub enum StmtKind {
    /// Only told the checker something.
    Nothing,
    Assign(usize, Expr),
    /// Change a field or an item: place, value.
    Set(Expr, Expr),
    /// Put a value at the end of a list: list, value.
    Add(Expr, Expr),
    /// Put a value somewhere in a list: list, position, value.
    Insert(Expr, Expr, Expr),
    If(Expr, Vec<Stmt>, Vec<Stmt>),
    While(Expr, Vec<Stmt>),
    For(For),
    /// Without a step, it goes up by 1.
    Range { slot: usize, start: Expr, end: Expr, step: Option<Expr>, body: Vec<Stmt> },
    Try(Try),
    Parallel(Parallel),
    Break,
    Continue,
    Return(Option<Expr>),
    Expr(Expr),
    /// What to print, and what comes after it if that is not a new line.
    Print(Vec<Expr>, Option<Expr>),
    /// Let every function read this value: the number of a constant. The first
    /// and the last lines of a program, so that it exists all that time.
    Share(usize, Expr),
    /// Run the tests of the program.
    Tests,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Part {
    Position,
    Item,
    Key,
    Value,
}

#[derive(Debug)]
pub struct For {
    /// The variables it sets each time, and to what.
    pub slots: Vec<(usize, Part)>,
    pub over: Expr,
    /// Holds the list when the loop needs one of its own.
    pub holder: usize,
    /// Filled in by own.rs: go through a list of its own, because the original
    /// is changed inside the loop or belongs to nobody.
    pub own_list: bool,
    pub body: Vec<Stmt>,
}

#[derive(Debug)]
pub struct Try {
    pub body: Vec<Stmt>,
    /// Where the text goes that says what went wrong.
    pub why: Option<usize>,
    pub handler: Vec<Stmt>,
    /// Filled in by own.rs: a number for each "try" in a function, from 1.
    pub id: usize,
    /// Filled in by own.rs: what the body uses that is also used outside it.
    pub shared: Vec<usize>,
}

/// Functions that run at the same time as each other.
#[derive(Debug)]
pub struct Parallel {
    pub jobs: Vec<Job>,
    /// If this is a loop: what the one function is called for, some of it at a time.
    pub over: Option<Over>,
}

#[derive(Debug)]
pub struct Job {
    /// Takes a group with its inputs, and gives back a group with its results.
    pub func: usize,
    pub inputs: Vec<Expr>,
    /// The locals that the results go to. Nothing else uses them before.
    pub results: Vec<usize>,
}

#[derive(Debug)]
pub enum Over {
    List(Expr),
    /// From this number up to, but not including, that one.
    Range(Expr, Expr),
}

impl Parallel {
    pub fn results(&self) -> impl Iterator<Item = usize> {
        self.jobs.iter().flat_map(|job| job.results.iter().copied())
    }

    fn exprs(&self) -> Vec<&Expr> {
        let over = match &self.over {
            None => vec![],
            Some(Over::List(list)) => vec![list],
            Some(Over::Range(start, end)) => vec![start, end],
        };
        self.jobs.iter().flat_map(|job| &job.inputs).chain(over).collect()
    }

    fn exprs_mut(&mut self) -> Vec<&mut Expr> {
        let over = match &mut self.over {
            None => vec![],
            Some(Over::List(list)) => vec![list],
            Some(Over::Range(start, end)) => vec![start, end],
        };
        self.jobs.iter_mut().flat_map(|job| &mut job.inputs).chain(over).collect()
    }
}

#[derive(Debug, Default)]
pub struct Func {
    pub name: String,
    /// The first `params` locals are the inputs.
    pub params: usize,
    pub locals: Vec<Type>,
    /// What each local is called in the source; empty for the compiler's own.
    pub names: Vec<String>,
    /// Filled in by own.rs: whether each local owns its value or only looks at it.
    pub owned: Vec<bool>,
    /// Filled in by own.rs: the innermost "try" that all uses of a local are
    /// inside of, by number, or 0 if there is none.
    pub homes: Vec<usize>,
    pub returns: Option<Type>,
    pub body: Vec<Stmt>,
}

pub type Records = HashMap<String, Vec<(String, Type)>>;

/// A function that an AI model can use.
#[derive(Debug)]
pub struct Tool {
    pub name: String,
    pub about: String,
    /// A group with everything the tool needs.
    pub input: Type,
    /// What each input is if it is left out, as JSON.
    pub defaults: Vec<Option<String>>,
    /// The function that takes such a group and gives back text.
    pub run: usize,
}

/// A model and the tools it can use. "serve" is one too, without a model.
#[derive(Debug)]
pub struct Agent {
    pub name: String,
    pub about: String,
    pub model: String,
    pub tools: Vec<usize>,
    pub rounds: i64,
    /// How many tokens one question may take; 0 is as many as it needs.
    pub tokens: i64,
}

/// A function that answers visitors.
#[derive(Debug)]
pub struct Page {
    pub path: String,
    pub func: usize,
    pub line: usize,
    pub col: usize,
}

pub struct Program {
    pub records: Records,
    /// What the values of each group are if they are left out, as JSON.
    pub defaults: HashMap<String, Vec<Option<String>>>,
    pub funcs: Vec<Func>,
    pub tools: Vec<Tool>,
    pub agents: Vec<Agent>,
    /// Talks to an AI app over its normal output, so nothing else may go there.
    pub serves: bool,
    pub pages: Vec<Page>,
    /// Whether there is a "serve on".
    pub is_site: bool,
    pub main: Func,
    /// The type of each value that every function can read.
    pub constants: Vec<Type>,
    /// The name of every file this was made of, without ".ri".
    pub files: Vec<String>,
    /// If the program is only being tested: the name of each test, and its
    /// function. They run instead of `main`.
    pub tests: Option<Vec<(String, usize)>>,
}

impl Expr {
    /// The parts of this expression, in the order they are worked out.
    pub fn parts(&self) -> Vec<&Expr> {
        use ExprKind::*;
        match &self.kind {
            Int(_) | Float(_) | Bool(_) | Str(_) | Local { .. } | Constant(_) | Agent(..) | Kind(_) => vec![],
            Neg(a) | Not(a) | Convert(a) | Field(a, _) | Len(a) | Sort(a, _) | Rearrange(a, _) => vec![a],
            // The position comes first, in case working it out changes the list.
            Pop(a, at) => at.iter().map(|at| &**at).chain([&**a]).collect(),
            Ask { talk, question, agent } => vec![question, agent, talk],
            Choose(a, b, c) | Get(a, b, c) => vec![a, b, c],
            Mixed(items) => items.iter().map(|(item, _)| item).collect(),
            Best { list, .. } => vec![list],
            // Taking an item off first could free what "a" looks into.
            Index(a, b) => if b.pops() { vec![b, a] } else { vec![a, b] },
            Binary(_, a, b) | And(a, b) | Or(a, b) | In(a, b) | Pick { a, b, .. } => vec![a, b],
            Call(_, items) | List(items) | Dict(items) | Record(items) | Runtime(_, items, _) => items.iter().collect(),
        }
    }

    pub fn parts_mut(&mut self) -> Vec<&mut Expr> {
        use ExprKind::*;
        match &mut self.kind {
            Int(_) | Float(_) | Bool(_) | Str(_) | Local { .. } | Constant(_) | Agent(..) | Kind(_) => vec![],
            Neg(a) | Not(a) | Convert(a) | Field(a, _) | Len(a) | Sort(a, _) | Rearrange(a, _) => vec![a],
            // The position comes first, in case working it out changes the list.
            Pop(a, at) => at.iter_mut().map(|at| &mut **at).chain([&mut **a]).collect(),
            Ask { talk, question, agent } => vec![question, agent, talk],
            Choose(a, b, c) | Get(a, b, c) => vec![a, b, c],
            Mixed(items) => items.iter_mut().map(|(item, _)| item).collect(),
            Best { list, .. } => vec![list],
            // Taking an item off first could free what "a" looks into.
            Index(a, b) => if b.pops() { vec![b, a] } else { vec![a, b] },
            Binary(_, a, b) | And(a, b) | Or(a, b) | In(a, b) | Pick { a, b, .. } => vec![a, b],
            Call(_, items) | List(items) | Dict(items) | Record(items) | Runtime(_, items, _) => items.iter_mut().collect(),
        }
    }

    /// Whether this is a constant or a part of one, which nothing changes.
    pub fn is_fixed(&self) -> bool {
        match &self.kind {
            ExprKind::Constant(_) => true,
            ExprKind::Field(a, _) => a.is_fixed(),
            ExprKind::Index(a, b) => a.ty != Type::Str && a.is_fixed() && !b.ty.on_heap(),
            _ => false,
        }
    }

    /// What working this out changes: the list an item is taken off, or the
    /// conversation that goes on.
    pub fn changes(&self) -> Option<&Expr> {
        match &self.kind {
            ExprKind::Pop(place, _) | ExprKind::Ask { talk: place, .. } => Some(place),
            _ => None,
        }
    }

    /// Changes something somewhere inside, like taking an item off a list.
    pub fn pops(&self) -> bool {
        match &self.kind {
            ExprKind::Pop(..) | ExprKind::Ask { .. } => true,
            // `parts` asks this too, which would double the work at each level of a[b[c[d]]].
            ExprKind::Index(a, b) => a.pops() || b.pops(),
            _ => self.parts().into_iter().any(Expr::pops),
        }
    }

    /// The local this is a part of, if it is a part of one.
    pub fn root(&self) -> Option<usize> {
        match &self.kind {
            ExprKind::Local { slot, .. } => Some(*slot),
            ExprKind::Field(a, _) => a.root(),
            // A letter of a text is a new text.
            ExprKind::Index(a, _) if a.ty != Type::Str => a.root(),
            ExprKind::Best { list, .. } => list.root(),
            _ => None,
        }
    }

    pub fn visit_mut(&mut self, f: &mut impl FnMut(&mut Expr)) {
        for part in self.parts_mut() {
            part.visit_mut(f);
        }
        f(self);
    }

    pub fn visit(&self, f: &mut impl FnMut(&Expr)) {
        for part in self.parts() {
            part.visit(f);
        }
        f(self);
    }
}

impl Stmt {
    pub fn new(kind: StmtKind) -> Stmt {
        Stmt { kind, line: 0, col: 0, drops: Vec::new() }
    }

    pub fn exprs(&self) -> Vec<&Expr> {
        match &self.kind {
            StmtKind::Assign(_, a) | StmtKind::If(a, ..) | StmtKind::While(a, _) | StmtKind::Expr(a) => vec![a],
            StmtKind::Set(a, b) | StmtKind::Add(a, b) => vec![a, b],
            StmtKind::Insert(a, b, c) => vec![a, b, c],
            StmtKind::For(f) => vec![&f.over],
            StmtKind::Range { start, end, step, .. } => [start, end].into_iter().chain(step).collect(),
            StmtKind::Return(value) => value.iter().collect(),
            StmtKind::Print(items, end) => items.iter().chain(end).collect(),
            StmtKind::Parallel(p) => p.exprs(),
            StmtKind::Share(_, value) => vec![value],
            StmtKind::Try(_) | StmtKind::Break | StmtKind::Continue | StmtKind::Tests | StmtKind::Nothing => vec![],
        }
    }

    pub fn exprs_mut(&mut self) -> Vec<&mut Expr> {
        match &mut self.kind {
            StmtKind::Assign(_, a) | StmtKind::If(a, ..) | StmtKind::While(a, _) | StmtKind::Expr(a) => vec![a],
            StmtKind::Set(a, b) | StmtKind::Add(a, b) => vec![a, b],
            StmtKind::Insert(a, b, c) => vec![a, b, c],
            StmtKind::For(f) => vec![&mut f.over],
            StmtKind::Range { start, end, step, .. } => [start, end].into_iter().chain(step).collect(),
            StmtKind::Return(value) => value.iter_mut().collect(),
            StmtKind::Print(items, end) => items.iter_mut().chain(end).collect(),
            StmtKind::Parallel(p) => p.exprs_mut(),
            StmtKind::Share(_, value) => vec![value],
            StmtKind::Try(_) | StmtKind::Break | StmtKind::Continue | StmtKind::Tests | StmtKind::Nothing => vec![],
        }
    }

    pub fn bodies(&self) -> Vec<&Vec<Stmt>> {
        match &self.kind {
            StmtKind::If(_, a, b) => vec![a, b],
            StmtKind::While(_, a) | StmtKind::Range { body: a, .. } => vec![a],
            StmtKind::For(f) => vec![&f.body],
            StmtKind::Try(t) => vec![&t.body, &t.handler],
            _ => vec![],
        }
    }

    pub fn bodies_mut(&mut self) -> Vec<&mut Vec<Stmt>> {
        match &mut self.kind {
            StmtKind::If(_, a, b) => vec![a, b],
            StmtKind::While(_, a) | StmtKind::Range { body: a, .. } => vec![a],
            StmtKind::For(f) => vec![&mut f.body],
            StmtKind::Try(t) => vec![&mut t.body, &mut t.handler],
            _ => vec![],
        }
    }
}

/// Every statement, including those inside others.
pub fn each_stmt(body: &[Stmt], f: &mut impl FnMut(&Stmt)) {
    for stmt in body {
        f(stmt);
        for inner in stmt.bodies() {
            each_stmt(inner, f);
        }
    }
}

pub fn each_stmt_mut(body: &mut [Stmt], f: &mut impl FnMut(&mut Stmt)) {
    for stmt in body {
        f(stmt);
        for inner in stmt.bodies_mut() {
            each_stmt_mut(inner, f);
        }
    }
}
