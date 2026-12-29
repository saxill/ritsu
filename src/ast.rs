/// The program as written.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Type {
    Int,
    Float,
    Bool,
    Str,
    List(Box<Type>),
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
        matches!(self, Type::Str | Type::List(_) | Type::Record(_) | Type::Group(_))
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
    /// The last part is the field in "by=.field".
    Call(String, Vec<Expr>, Option<String>),
    Method(Box<Expr>, String, Vec<Expr>),
    Field(Box<Expr>, String),
    Index(Box<Expr>, Box<Expr>),
    List(Vec<Expr>),
    /// (name = value, name = value)
    Group(Vec<(String, Expr)>),
    /// item, container
    In(Box<Expr>, Box<Expr>),
    Convert(Box<Expr>, Type),
}

#[derive(Debug)]
pub struct Stmt {
    pub kind: StmtKind,
    pub line: usize,
    pub col: usize,
}

#[derive(Debug)]
pub enum StmtKind {
    Assign(String, Expr),
    /// name is type = value, or just name is type
    Declare(String, Type, Option<Expr>),
    /// Change a field or an item: place, value
    Set(Expr, Expr),
    For(String, Expr, Vec<Stmt>),
    If(Expr, Vec<Stmt>, Vec<Stmt>),
    While(Expr, Vec<Stmt>),
    Break,
    Continue,
    Return(Option<Expr>),
    Expr(Expr),
    /// serve [tool, tool]
    Serve(Vec<Named>),
}

/// The name of something made elsewhere in the program.
#[derive(Debug, Clone)]
pub struct Named {
    pub name: String,
    pub line: usize,
    pub col: usize,
}

#[derive(Debug)]
pub struct Func {
    pub name: String,
    /// Started with "tool", so AI models can use it.
    pub is_tool: bool,
    /// The text on its first lines, which says what it does.
    pub about: String,
    pub params: Vec<(String, Type)>,
    pub returns: Option<Type>,
    pub body: Vec<Stmt>,
    pub line: usize,
    pub col: usize,
}

#[derive(Debug)]
pub struct Agent {
    pub name: String,
    /// The text on its first lines: what the model is told before anything else.
    pub about: String,
    pub model: String,
    pub tools: Vec<Named>,
    pub line: usize,
    pub col: usize,
}

#[derive(Debug)]
pub struct Record {
    pub name: String,
    pub fields: Vec<(String, Type)>,
    pub line: usize,
    pub col: usize,
}

#[derive(Debug)]
pub struct Program {
    pub records: Vec<Record>,
    /// Every use of a type name that is not built in, to be checked later.
    pub named_types: Vec<(String, usize, usize)>,
    pub funcs: Vec<Func>,
    pub agents: Vec<Agent>,
    pub main: Vec<Stmt>,
}
