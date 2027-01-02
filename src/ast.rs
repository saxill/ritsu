/// The program as written.
use std::rc::Rc;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Type {
    Int,
    Float,
    Bool,
    Str,
    List(Box<Type>),
    /// What the keys are, and what they lead to.
    Dict(Box<Type>, Box<Type>),
    /// A type made with "group Name(...)".
    Record(String),
    /// A group without a name: what each value is called, and its type.
    Group(Vec<(String, Type)>),
    /// Not known yet: what an empty list holds, until something is put in it.
    Unknown(usize),
    /// What a function gives back when it gives back nothing.
    Nothing,
}

impl Type {
    pub fn list(of: Type) -> Type {
        Type::List(Box::new(of))
    }

    pub fn dict(key: Type, value: Type) -> Type {
        Type::Dict(Box::new(key), Box::new(value))
    }

    /// With "a" or "an" in front, for messages.
    pub fn a(&self) -> String {
        let name = self.name();
        match self {
            Type::Nothing => name,
            _ if name.starts_with(['a', 'e', 'i', 'o', 'u', 'A', 'E', 'I', 'O', 'U']) => format!("an {name}"),
            _ => format!("a {name}"),
        }
    }

    pub fn name(&self) -> String {
        match self {
            Type::Int => "int".into(),
            Type::Float => "float".into(),
            Type::Bool => "bool".into(),
            Type::Str => "str".into(),
            Type::List(of) => format!("list[{}]", of.name()),
            Type::Dict(key, value) => format!("dict[{}, {}]", key.name(), value.name()),
            Type::Record(name) => name.clone(),
            Type::Group(fields) => {
                let fields: Vec<String> = fields.iter().map(|(name, ty)| format!("{name} is {}", ty.name())).collect();
                format!("group ({})", fields.join(", "))
            }
            Type::Unknown(_) => "...".into(),
            Type::Nothing => "nothing".into(),
        }
    }

    pub fn is_number(&self) -> bool {
        matches!(self, Type::Int | Type::Float)
    }

    /// Lives in memory that has to be freed.
    pub fn on_heap(&self) -> bool {
        matches!(self, Type::Str | Type::List(_) | Type::Dict(..) | Type::Record(_) | Type::Group(_))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    FloorDiv,
    Mod,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    BitAnd,
    BitOr,
    BitXor,
    /// <<
    Left,
    /// >>
    Right,
}

impl BinOp {
    pub fn text(self) -> &'static str {
        match self {
            BinOp::Add => "+",
            BinOp::Sub => "-",
            BinOp::Mul => "*",
            BinOp::Div => "/",
            BinOp::FloorDiv => "//",
            BinOp::Mod => "%",
            BinOp::Eq => "==",
            BinOp::Ne => "!=",
            BinOp::Lt => "<",
            BinOp::Le => "<=",
            BinOp::Gt => ">",
            BinOp::Ge => ">=",
            BinOp::BitAnd => "&",
            BinOp::BitOr => "|",
            BinOp::BitXor => "^",
            BinOp::Left => "<<",
            BinOp::Right => ">>",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Expr {
    pub kind: ExprKind,
    pub line: usize,
    pub col: usize,
}

#[derive(Debug, Clone)]
pub enum ExprKind {
    Int(i64),
    Float(f64),
    Bool(bool),
    Str(String),
    Name(String),
    Neg(Box<Expr>),
    Not(Box<Expr>),
    Binary(BinOp, Box<Expr>, Box<Expr>),
    And(Box<Expr>, Box<Expr>),
    Or(Box<Expr>, Box<Expr>),
    /// a ** b
    Power(Box<Expr>, Box<Expr>),
    /// The last part is the field in "by=.field".
    Call(String, Vec<Expr>, Option<String>),
    Method(Box<Expr>, String, Vec<Expr>),
    Field(Box<Expr>, String),
    Index(Box<Expr>, Box<Expr>),
    /// xs[from:to], where either can be left out.
    Part(Box<Expr>, Option<Box<Expr>>, Option<Box<Expr>>),
    List(Vec<Expr>),
    /// {key: value}
    Dict(Vec<(Expr, Expr)>),
    /// f"...": pieces of text and values, each with how to show it.
    Mixed(Vec<(Expr, Look)>),
    /// h"...": the same for a piece of a web page.
    Html(Vec<(Expr, Look)>),
    /// a if cond else b: cond, a, b
    Choose(Box<Expr>, Box<Expr>, Box<Expr>),
    Each(Box<Each>),
    /// An input that is given by its name: f(size=2)
    Given(String, Box<Expr>),
    /// (name = value, name = value)
    Group(Vec<(String, Expr)>),
    /// item, container
    In(Box<Expr>, Box<Expr>),
    Convert(Box<Expr>, Type),
}

impl Expr {
    /// The expressions right inside this one.
    pub fn parts(&self) -> Vec<&Expr> {
        use ExprKind::*;
        match &self.kind {
            Int(_) | Float(_) | Bool(_) | Str(_) | Name(_) => vec![],
            Neg(a) | Not(a) | Field(a, _) | Convert(a, _) | Given(_, a) => vec![a],
            Binary(_, a, b) | And(a, b) | Or(a, b) | Power(a, b) | Index(a, b) | In(a, b) => vec![a, b],
            Choose(a, b, c) => vec![a, b, c],
            Part(a, from, to) => [Some(a), from.as_ref(), to.as_ref()].into_iter().flatten().map(|part| &**part).collect(),
            Method(a, _, args) => [&**a].into_iter().chain(args).collect(),
            Call(_, items, _) | List(items) => items.iter().collect(),
            Dict(items) => items.iter().flat_map(|(key, value)| [key, value]).collect(),
            Mixed(items) | Html(items) => items.iter().map(|(item, _)| item).collect(),
            Group(items) => items.iter().map(|(_, item)| item).collect(),
            Each(each) => [Some(&each.over), each.key.as_ref(), Some(&each.item), each.only.as_ref()].into_iter().flatten().collect(),
        }
    }

    pub fn parts_mut(&mut self) -> Vec<&mut Expr> {
        use ExprKind::*;
        match &mut self.kind {
            Int(_) | Float(_) | Bool(_) | Str(_) | Name(_) => vec![],
            Neg(a) | Not(a) | Field(a, _) | Convert(a, _) | Given(_, a) => vec![a],
            Binary(_, a, b) | And(a, b) | Or(a, b) | Power(a, b) | Index(a, b) | In(a, b) => vec![a, b],
            Choose(a, b, c) => vec![a, b, c],
            Part(a, from, to) => [Some(a), from.as_mut(), to.as_mut()].into_iter().flatten().map(|part| &mut **part).collect(),
            Method(a, _, args) => [&mut **a].into_iter().chain(args).collect(),
            Call(_, items, _) | List(items) => items.iter_mut().collect(),
            Dict(items) => items.iter_mut().flat_map(|(key, value)| [key, value]).collect(),
            Mixed(items) | Html(items) => items.iter_mut().map(|(item, _)| item).collect(),
            Group(items) => items.iter_mut().map(|(_, item)| item).collect(),
            Each(each) => [Some(&mut each.over), each.key.as_mut(), Some(&mut each.item), each.only.as_mut()].into_iter().flatten().collect(),
        }
    }

    pub fn each(&self, found: &mut dyn FnMut(&Expr)) {
        found(self);
        self.parts().into_iter().for_each(|part| part.each(found));
    }
}

/// How to show a value, from what follows ":" in f"{price:>8.2f}".
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Look {
    /// '<', '>' or '^': where the value goes if there is room left.
    pub side: Option<char>,
    pub width: usize,
    /// Fill the room with zeros.
    pub zeros: bool,
    /// Put a comma between thousands.
    pub commas: bool,
    pub decimals: Option<usize>,
    pub percent: bool,
}

/// [item for names in over if only], or {key: item for ...}
#[derive(Debug, Clone)]
pub struct Each {
    pub key: Option<Expr>,
    pub item: Expr,
    pub names: Vec<Named>,
    pub over: Expr,
    pub only: Option<Expr>,
}

#[derive(Debug, Clone)]
pub struct Stmt {
    pub kind: StmtKind,
    pub line: usize,
    pub col: usize,
}

#[derive(Debug, Clone)]
pub enum StmtKind {
    Assign(String, Expr),
    /// name is type = value, or just name is type
    Declare(String, Type, Option<Expr>),
    /// Change a field or an item: place, value
    Set(Expr, Expr),
    /// Names, what to go through, body. With two names the first is the
    /// position or the key.
    For(Vec<Named>, Expr, Vec<Stmt>),
    /// Body, the name for what went wrong, what to do then.
    Try(Vec<Stmt>, Option<Named>, Vec<Stmt>),
    /// Every line at the same time.
    Parallel(Vec<Stmt>),
    /// Every round at the same time.
    ParallelFor(Vec<Named>, Expr, Vec<Stmt>),
    Assert(Expr),
    If(Expr, Vec<Stmt>, Vec<Stmt>),
    While(Expr, Vec<Stmt>),
    Break,
    Continue,
    Return(Option<Expr>),
    Expr(Expr),
    /// serve [tool, tool]
    Serve(Vec<Named>),
    /// serve on 8080
    ServeOn(Expr),
}

/// The name of something made elsewhere in the program.
#[derive(Debug, Clone)]
pub struct Named {
    pub name: String,
    pub line: usize,
    pub col: usize,
}

#[derive(Debug, Default)]
pub struct Func {
    pub name: String,
    /// Started with "tool", so AI models can use it.
    pub is_tool: bool,
    /// What visitors open it with, if it answers on the web.
    pub page: Option<Page>,
    /// The text on its first lines, which says what it does.
    pub about: String,
    pub params: Vec<(String, Type)>,
    /// What each input is if it is left out.
    pub defaults: Vec<Option<Expr>>,
    pub returns: Option<Type>,
    pub body: Vec<Stmt>,
    pub line: usize,
    pub col: usize,
}

/// page "/hello/{name}", or post, put, patch and delete.
#[derive(Debug)]
pub struct Page {
    pub method: &'static str,
    /// Without the types of what is in it.
    pub path: String,
}

#[derive(Debug)]
pub struct Agent {
    pub name: String,
    /// The text on its first lines: what the model is told before anything else.
    pub about: String,
    pub model: String,
    pub tools: Vec<Named>,
    /// How many times it may use tools for one question; 0 is the usual 50.
    pub rounds: i64,
    /// How many tokens one question may take; 0 is as many as it needs.
    pub tokens: i64,
    pub line: usize,
    pub col: usize,
}

#[derive(Debug)]
pub struct Record {
    pub name: String,
    pub fields: Vec<(String, Type)>,
    /// What each value is if it is left out.
    pub defaults: Vec<Option<Expr>>,
    pub line: usize,
    pub col: usize,
}

/// A line outside all functions like LIMIT = 10, whose value never changes.
#[derive(Debug)]
pub struct Constant {
    pub name: String,
    pub ty: Option<Type>,
    pub value: Expr,
    pub line: usize,
    pub col: usize,
}

#[derive(Debug, Default)]
pub struct Program {
    pub records: Vec<Record>,
    /// Every use of a type name that is not built in, to be checked later.
    pub named_types: Vec<(String, usize, usize)>,
    pub funcs: Vec<Rc<Func>>,
    pub agents: Vec<Agent>,
    /// test "name": ...
    pub tests: Vec<Rc<Func>>,
    /// page "/": ...
    pub pages: Vec<Rc<Func>>,
    /// The other files this one uses.
    pub imports: Vec<Named>,
    /// Filled in by files.rs, as is the rest: what functions can read.
    pub constants: Vec<Constant>,
    /// The name of every file this was made of.
    pub files: Vec<String>,
    /// Which of those files are libraries that come with ritsu.
    pub libraries: Vec<bool>,
    pub main: Vec<Stmt>,
}
