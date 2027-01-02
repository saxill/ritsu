//! Two ways to write one program. The human syntax (.ri) is easy to read. The
//! agent syntax (.ria) says the same in fewer tokens, for AI models, which pay
//! for every one they read or write.
//!
//! There is only one language: the compiler reads the human syntax, and what an
//! agent wrote is turned into that first. So the two can't come to mean
//! different things. Places in the text are kept, so that mistakes are shown
//! where the agent made them.

mod read;
mod words;
mod write;

use crate::error::Error;
use crate::parser;
use crate::lexer::{self, Piece, Tok, Token};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Form {
    Human,
    Agent,
}

impl Form {
    pub fn of(ending: &str) -> Option<Form> {
        match ending {
            "ri" => Some(Form::Human),
            "ria" => Some(Form::Agent),
            _ => None,
        }
    }

    pub fn ending(self) -> &'static str {
        match self {
            Form::Human => "ri",
            Form::Agent => "ria",
        }
    }

    pub fn other(self) -> Form {
        match self {
            Form::Human => Form::Agent,
            Form::Agent => Form::Human,
        }
    }
}

/// Line and column, both from 1.
type Place = (usize, usize);

/// A value.
#[derive(Debug, Clone)]
struct Node {
    what: What,
    at: Place,
}

#[derive(Debug, Clone)]
enum What {
    /// As written, like 0xff or 1_000.
    Number(String),
    Name(String),
    /// True and False too.
    Word(&'static str),
    Text(String),
    /// Text with values in it, and whether it is a piece of a web page.
    Mixed(bool, Vec<Part>),
    Binary(&'static str, Box<Node>, Box<Node>),
    Not(Box<Node>),
    /// - or ~
    Sign(&'static str, Box<Node>),
    Power(Box<Node>, Box<Node>),
    /// a < b < c, a in b, a not in b
    Compare(Box<Node>, Vec<(&'static str, Node)>),
    /// value, condition, other value
    Choose(Box<[Node; 3]>),
    Convert(Box<Node>, Type),
    Call(Box<Node>, Vec<Given>),
    Field(Box<Node>, String),
    Index(Box<Node>, Box<Node>),
    Slice(Box<Node>, Option<Box<Node>>, Option<Box<Node>>),
    /// x[::-1]
    Backwards(Box<Node>),
    Group(Vec<(String, Node)>),
    List(Vec<Node>),
    Dict(Vec<(Node, Node)>),
    Each(Box<Each>),
}

#[derive(Debug, Clone)]
enum Part {
    Text(String),
    /// A value, and what follows its ":".
    Value(Node, Option<String>),
}

/// What a function is given.
#[derive(Debug, Clone)]
enum Given {
    Value(Node),
    Named(String, Node, Place),
    /// by=.field
    By(String, Place),
}

#[derive(Debug, Clone)]
struct Each {
    key: Option<Node>,
    item: Node,
    names: Vec<Names>,
    over: Node,
    only: Option<Node>,
}

/// A name in a loop, or several in brackets that take a value apart.
#[derive(Debug, Clone)]
struct Names {
    in_brackets: bool,
    names: Vec<(String, Place)>,
}

#[derive(Debug, Clone)]
enum Type {
    Name(String, Place),
    List(Box<Type>),
    Dict(Box<Type>, Box<Type>),
    Group(Vec<Input>),
}

#[derive(Debug, Clone)]
struct Input {
    name: String,
    at: Place,
    ty: Type,
    value: Option<Node>,
}

#[derive(Debug, Clone)]
struct Line {
    what: Do,
    at: Place,
    /// Whether an empty line is above it.
    gap: bool,
    /// The note behind it. For lines with a block, that is in the block.
    note: Option<String>,
}

#[derive(Debug, Clone, Default)]
struct Block {
    /// Behind the line above the block.
    note: Option<String>,
    lines: Vec<Line>,
}

#[derive(Debug, Clone)]
enum Do {
    /// A line that is only a note.
    Note(String),
    Import(Vec<(String, Place)>),
    Group(String, Vec<Input>),
    Func(Box<Func>),
    Agent(Box<Agent>),
    Test(String, Block),
    Serve(Vec<(String, Place)>),
    ServeOn(Node),
    If(Node, Block, Otherwise),
    While(Node, Block),
    For(Box<For>),
    Parallel(Block),
    Try(Block, Option<(String, Place)>, Block),
    /// break, continue and pass
    Word(&'static str),
    Return(Option<Node>),
    Assert(Node),
    Let(String, Type, Option<Node>),
    Set(Node, &'static str, Node),
    SetMany(Vec<Node>, Vec<Node>),
    Value(Node),
    /// A value alone on a line of the agent syntax, before it is known whether
    /// it is the last of a function. None is left once a program has been read.
    Bare(Node),
}

#[derive(Debug, Clone)]
enum Otherwise {
    Nothing,
    /// Another "if".
    Elif(Box<Line>),
    Else(Block),
}

#[derive(Debug, Clone)]
struct For {
    is_parallel: bool,
    names: Vec<Names>,
    over: Node,
    block: Block,
}

/// A function, a tool or a page.
#[derive(Debug, Clone)]
struct Func {
    /// "func", "tool", or what a page starts with.
    word: &'static str,
    /// For a page, its address in the way of the agent syntax: /users/{id:int}
    name: String,
    name_at: Place,
    inputs: Vec<Input>,
    gives: Option<Type>,
    about: String,
    block: Block,
}

#[derive(Debug, Clone)]
struct Agent {
    name: String,
    model: String,
    model_at: Place,
    /// As it was written, if it was.
    rounds: Option<(String, Place)>,
    tokens: Option<(String, Place)>,
    tools: Vec<(String, Place)>,
    about: String,
}

/// Words that start something, and are ordinary names elsewhere.
const STARTS: [&str; 12] = ["serve", "tool", "agent", "group", "test", "page", "post", "put", "patch", "delete", "parallel", "pass"];
const PAGES: [&str; 5] = ["page", "post", "put", "patch", "delete"];
/// Words from other languages, which a line of the agent syntax would otherwise
/// take for the name of a new function.
const NOT_WORDS: [&str; 10] = ["fn", "class", "unless", "until", "loop", "match", "with", "lambda", "switch", "case"];

/// Whether this reads as something said to an agent, not the name of a model.
fn is_sentence(model: &str) -> bool {
    !model.contains(['-', ':', '/']) && (model.contains(char::is_whitespace) || model.ends_with(['.', '!', '?']))
}

/// The same program in the other syntax, tidied up.
pub fn translate(source: &str, from: Form) -> std::result::Result<String, Vec<Error>> {
    // What the compiler can't read is said the way the compiler says it.
    parser::parse(lex(source, from, 0)?)?;
    let program = read::program(source, from)?;
    let made = write::program(&program, from.other());
    // Nothing leaves here that would not come back as the same.
    let back = read::program(&made, from.other()).map_err(|found| vec![lost(found.first())])?;
    match first_difference(&write::program(&program, from), &write::program(&back, from)) {
        None => Ok(made),
        Some(_) => Err(vec![lost(None)]),
    }
}

fn lost(why: Option<&Error>) -> Error {
    let why = why.map_or(String::new(), |e| format!(" (line {} of it: {})", e.line, e.msg));
    let msg = format!("this program can't be translated without changing it{why}; that is a mistake in ritsu, so please report it");
    Error { line: 1, col: 1, msg, short: Some("ritsu bug: translation differs".into()) }
}

/// Whether two texts are the same program, whichever syntax each is in.
/// None if one of them can't be read.
pub fn same(a: (&str, Form), b: (&str, Form)) -> Option<bool> {
    let tidy = |(text, form)| Some(write::program(&read::program(text, form).ok()?, Form::Human));
    Some(first_difference(&tidy(a)?, &tidy(b)?).is_none())
}

fn first_difference(a: &str, b: &str) -> Option<usize> {
    (a != b).then(|| a.lines().zip(b.lines()).position(|(a, b)| a != b).unwrap_or(0) + 1)
}

/// The words of a program for the compiler, with the places they have in
/// `source`. `before` is added to each line number.
pub fn lex(source: &str, form: Form, before: usize) -> std::result::Result<Vec<Token>, Vec<Error>> {
    if form == Form::Human {
        return lexer::lex(source, before).map_err(|e| vec![e]);
    }
    let moved = |e: Error| Error { line: e.line + before, ..e };
    let program = read::program(source, form).map_err(|found| found.into_iter().map(moved).collect::<Vec<_>>())?;
    let (text, places) = write::with_places(&program);
    let place = |line: usize, col: usize| {
        let after = places.partition_point(|(made, _)| *made <= (line, col));
        let (line, col) = places.get(after.saturating_sub(1)).map_or((1, 1), |(_, place)| *place);
        (line + before, col)
    };
    let mut tokens = lexer::lex(&text, 0).map_err(|e| {
        let (line, col) = place(e.line, e.col);
        vec![Error { line, col, ..e }]
    })?;
    move_all(&mut tokens, &place);
    Ok(tokens)
}

fn move_all(tokens: &mut [Token], place: &dyn Fn(usize, usize) -> Place) {
    for token in tokens {
        (token.line, token.col) = place(token.line, token.col);
        if let Tok::Mixed(pieces) | Tok::Html(pieces) = &mut token.tok {
            for piece in pieces {
                if let Piece::Code(tokens, _) = piece {
                    move_all(tokens, place);
                }
            }
        }
    }
}
