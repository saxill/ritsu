//! Reads a program in either syntax. What it finds is the same for both, down
//! to notes and empty lines, so that either can be written from it.

use super::words::{self, Token, Word};
use super::{Agent, Block, Do, Each, For, Form, Func, Given, Input, Line, NOT_WORDS, Names, Node, Otherwise, PAGES, Place, STARTS, Type, What, is_sentence};
use crate::error::{Error, Result, Short, err};

pub fn program(source: &str, form: Form) -> std::result::Result<Vec<Line>, Vec<Error>> {
    let mut reader = Reader::new(words::all(source, form).map_err(|e| vec![e])?, form);
    let lines = reader.lines(true);
    if reader.errors.is_empty() {
        unused(&lines, &mut reader.errors);
    }
    if reader.errors.is_empty() { Ok(lines) } else { Err(reader.errors) }
}

/// The value between "{" and "}" in a text. `end` is where the "}" is.
pub fn value(mut tokens: Vec<Token>, end: Place, form: Form) -> Result<Node> {
    tokens.push(Token { word: Word::End, spaced: false, at: end });
    let mut reader = Reader::new(tokens, form);
    let value = reader.expr()?;
    if !matches!(reader.word(), Word::End) {
        return reader.fail("expected \"}\" here");
    }
    Ok(value)
}

/// Values that stand alone on a line of the agent syntax and are not given back.
fn unused(lines: &[Line], errors: &mut Vec<Error>) {
    for line in lines {
        match &line.what {
            Do::Bare(_) => {
                let msg = "this value is not used; only the last line of a function gives back by itself, so write return before it";
                errors.extend(err::<()>(line.at.0, line.at.1, msg).short("write return value").err());
            }
            Do::Func(func) => unused(&func.block.lines, errors),
            Do::Test(_, block) | Do::While(_, block) | Do::Parallel(block) => unused(&block.lines, errors),
            Do::For(found) => unused(&found.block.lines, errors),
            Do::Try(block, _, other) => {
                unused(&block.lines, errors);
                unused(&other.lines, errors);
            }
            Do::If(_, block, other) => {
                unused(&block.lines, errors);
                match other {
                    Otherwise::Nothing => {}
                    Otherwise::Elif(line) => unused(std::slice::from_ref(&**line), errors),
                    Otherwise::Else(block) => unused(&block.lines, errors),
                }
            }
            _ => {}
        }
    }
}

struct Reader {
    tokens: Vec<Token>,
    at: usize,
    form: Form,
    /// Notes from where the other syntax has no place for them. They go above
    /// the line that is being read.
    notes: Vec<Line>,
    errors: Vec<Error>,
}

const COMPARE: [&str; 6] = ["==", "!=", "<=", ">=", "<", ">"];
const LEVELS: [&[&str]; 6] = [&["|"], &["^"], &["&"], &["<<", ">>"], &["+", "-"], &["*", "//", "/", "%"]];
const CHANGE: [&str; 13] = ["=", "+=", "-=", "*=", "/=", "//=", "%=", "**=", "&=", "|=", "^=", "<<=", ">>="];

impl Reader {
    fn new(tokens: Vec<Token>, form: Form) -> Reader {
        Reader { tokens, at: 0, form, notes: Vec::new(), errors: Vec::new() }
    }

    fn ahead(&self, count: usize) -> &Token {
        &self.tokens[(self.at + count).min(self.tokens.len() - 1)]
    }

    fn word(&self) -> &Word {
        &self.ahead(0).word
    }

    fn place(&self) -> Place {
        self.ahead(0).at
    }

    fn is_agent(&self) -> bool {
        self.form == Form::Agent
    }

    fn fail<T>(&self, msg: impl Into<String>) -> Result<T> {
        let (line, col) = self.place();
        err(line, col, msg)
    }

    fn next(&mut self) -> Token {
        let token = self.ahead(0).clone();
        if self.at + 1 < self.tokens.len() {
            self.at += 1;
        }
        token
    }

    fn sign_at(&self, count: usize) -> Option<&'static str> {
        match self.ahead(count).word {
            Word::Sign(sign) => Some(sign),
            _ => None,
        }
    }

    fn is(&self, sign: &str) -> bool {
        self.sign_at(0) == Some(sign)
    }

    fn eat(&mut self, sign: &str) -> bool {
        let found = self.is(sign);
        if found {
            self.next();
        }
        found
    }

    fn need(&mut self, sign: &str) -> Result<()> {
        if self.eat(sign) { Ok(()) } else { self.fail(format!("expected \"{sign}\" here")) }
    }

    fn is_name(&self, count: usize) -> bool {
        matches!(self.ahead(count).word, Word::Name(_))
    }

    fn is_word(&self, name: &str) -> bool {
        matches!(self.word(), Word::Name(n) if n == name)
    }

    fn name(&mut self, what: &str) -> Result<(String, Place)> {
        match self.word().clone() {
            Word::Name(name) => Ok((name, self.next().at)),
            _ => self.fail(format!("expected {what} here")),
        }
    }

    /// A name, or one from another file like helpers.City.
    fn long_name(&mut self, what: &str) -> Result<(String, Place)> {
        let (mut name, at) = self.name(what)?;
        if self.is(".") && !(self.is_agent() && self.ahead(0).spaced) {
            self.next();
            name = format!("{name}.{}", self.name("a name")?.0);
        }
        Ok((name, at))
    }

    /// A text without values in it.
    fn plain_text(&mut self) -> Result<String> {
        match self.word().clone() {
            Word::Value(Node { what: What::Text(text), .. }) => {
                self.next();
                Ok(text)
            }
            Word::Value(Node { what: What::Mixed(..), .. }) => self.fail("no values can go into this text; to show a \"{\", write \"{{\"").short("{ -> {{"),
            _ => self.fail("expected a text here"),
        }
    }

    fn is_text(&self, count: usize) -> bool {
        matches!(&self.ahead(count).word, Word::Value(Node { what: What::Text(_) | What::Mixed(..), .. }))
    }

    /// Between two things in brackets. False if there is no other one.
    fn another(&mut self, end: &str) -> bool {
        if self.eat(",") {
            return !self.is(end);
        }
        self.is_agent() && !self.is(end) && !matches!(self.word(), Word::End)
    }

    // Lines

    /// Up to the end of the block, or of the program.
    fn lines(&mut self, is_top: bool) -> Vec<Line> {
        let mut lines: Vec<Line> = Vec::new();
        loop {
            match self.word() {
                Word::End => return lines,
                Word::Dedent => {
                    self.next();
                    if !is_top {
                        return lines;
                    }
                }
                _ => match self.line(is_top) {
                    Ok(line) => {
                        lines.append(&mut self.notes);
                        lines.push(line);
                    }
                    Err(error) => self.skip(error),
                },
            }
        }
    }

    /// Note a mistake, and go on behind the line it is in and all below it.
    fn skip(&mut self, error: Error) {
        self.errors.push(error);
        loop {
            while !matches!(self.word(), Word::NewLine | Word::End | Word::Dedent | Word::Indent) {
                self.next();
            }
            if matches!(self.word(), Word::NewLine) {
                self.next();
            }
            let mut depth = 0;
            while matches!(self.word(), Word::Indent) || depth > 0 && !matches!(self.word(), Word::End) {
                match self.next().word {
                    Word::Indent => depth += 1,
                    Word::Dedent => depth -= 1,
                    _ => {}
                }
            }
            if !matches!(self.sign_at(0), Some("else" | "elif" | "except")) {
                return;
            }
        }
    }

    fn line(&mut self, is_top: bool) -> Result<Line> {
        let gap = matches!(self.word(), Word::Gap);
        if gap {
            self.next();
        }
        let at = self.place();
        let what = self.what(is_top)?;
        // What has a block ends with it.
        let has_block = matches!(
            what,
            Do::Func(_) | Do::Test(..) | Do::If(..) | Do::While(..) | Do::For(_) | Do::Parallel(_) | Do::Try(..)
        ) || matches!(what, Do::Agent(_)) && !self.is_agent();
        let mut note = None;
        if !has_block {
            note = self.end_line()?;
        }
        Ok(Line { what, at, gap, note })
    }

    /// The end of a line, and the note behind it.
    fn end_line(&mut self) -> Result<Option<String>> {
        let note = match self.word().clone() {
            Word::Note(note) => {
                self.next();
                Some(note)
            }
            _ => None,
        };
        match self.word() {
            Word::NewLine => {
                self.next();
                Ok(note)
            }
            Word::End | Word::Dedent => Ok(note),
            Word::Indent => self.fail("this line is indented more than it should be"),
            Word::Sign("-") if self.is_agent() => self.minus(),
            Word::Sign("is") if self.is_agent() => self.fail("write the type after a \":\", like n:int = 5").short("is -> :"),
            _ => self.fail("expected the line to end here"),
        }
    }

    fn what(&mut self, is_top: bool) -> Result<Do> {
        if let Word::OwnNote(note) = self.word().clone() {
            self.next();
            return Ok(Do::Note(note));
        }
        if matches!(self.word(), Word::Indent) {
            return self.fail("this line is indented more than it should be");
        }
        if is_top {
            if let Some(what) = self.top()? {
                return Ok(what);
            }
        }
        if let Word::Sign(sign) = *self.word() {
            match sign {
                "if" => {
                    self.next();
                    return self.if_rest();
                }
                "while" => {
                    self.next();
                    let condition = self.expr()?;
                    return Ok(Do::While(condition, self.block()?));
                }
                "for" => {
                    self.next();
                    return self.for_rest(false);
                }
                "try" => {
                    self.next();
                    let mut block = self.block()?;
                    self.notes_into(&mut block, &["except"]);
                    if !self.eat("except") {
                        return self.fail("a \"try\" needs an \"except why\" below it, saying what to do then").short("try needs except why");
                    }
                    let why = if self.is_name(0) { Some(self.name("a name")?) } else { None };
                    return Ok(Do::Try(block, why, self.block()?));
                }
                "assert" => {
                    self.next();
                    return Ok(Do::Assert(self.expr()?));
                }
                "break" | "continue" => {
                    self.next();
                    return Ok(Do::Word(sign));
                }
                "return" => {
                    self.next();
                    let is_empty = matches!(self.word(), Word::NewLine | Word::Note(_) | Word::End | Word::Dedent);
                    return Ok(Do::Return(if is_empty { None } else { Some(self.value()?) }));
                }
                "else" | "elif" => return self.fail(format!("this \"{sign}\" has no \"if\" right above it")),
                "except" => return self.fail("this \"except\" has no \"try\" right above it"),
                "func" | "def" => return self.fail("a function starts at the left, not inside another block"),
                "import" => return self.fail("\"import\" can't be inside another block"),
                _ => {}
            }
        }
        let ends = matches!(self.ahead(1).word, Word::NewLine | Word::Note(_) | Word::End);
        if self.is_word("pass") && ends {
            self.next();
            return Ok(Do::Word("pass"));
        }
        if self.is_word("parallel") {
            let is_block = self.sign_at(1) == Some(":");
            let is_block = if self.is_agent() { ends || is_block && matches!(self.ahead(2).word, Word::NewLine | Word::Note(_)) } else { is_block };
            if is_block {
                self.next();
                return Ok(Do::Parallel(self.block()?));
            }
            if self.sign_at(1) == Some("for") {
                self.next();
                self.next();
                return self.for_rest(true);
            }
        }
        let types = if self.is_agent() { ":" } else { "is" };
        if self.is_name(0) && self.sign_at(1) == Some(types) {
            let name = self.name("a name")?.0;
            self.next();
            let ty = self.ty()?;
            let value = if self.eat("=") { Some(self.value()?) } else { None };
            return Ok(Do::Let(name, ty, value));
        }
        let first = self.value()?;
        if self.is_agent() {
            if self.eat(";") {
                return Ok(Do::Value(first));
            }
            if self.is("++") {
                let at = self.next().at;
                return Ok(Do::Set(first, "+=", Node { what: What::Number("1".into()), at }));
            }
            let ends = matches!(self.word(), Word::NewLine | Word::Note(_) | Word::End | Word::Dedent);
            if ends && !matches!(first.what, What::Call(..)) {
                return Ok(Do::Bare(first));
            }
        }
        if self.is(",") {
            let mut names = vec![first];
            while self.eat(",") {
                if !self.is("=") {
                    names.push(self.expr()?);
                }
            }
            self.need("=")?;
            let mut values = vec![self.expr()?];
            while self.eat(",") {
                values.push(self.expr()?);
            }
            return Ok(Do::SetMany(names, values));
        }
        match CHANGE.iter().find(|sign| self.is(sign)) {
            Some(sign) => {
                self.next();
                let value = if *sign == "=" { self.value()? } else { self.expr()? };
                Ok(Do::Set(first, sign, value))
            }
            None => Ok(Do::Value(first)),
        }
    }

    /// What can only be at the left of a file.
    fn top(&mut self) -> Result<Option<Do>> {
        if self.is("def") {
            return self.fail("leave out \"def\"").short("drop def");
        }
        if self.eat("import") {
            let mut names = vec![self.name("the name of a file")?];
            while self.eat(",") || self.is_agent() && self.is_name(0) {
                names.push(self.name("the name of a file")?);
            }
            return Ok(Some(Do::Import(names)));
        }
        if self.eat("func") {
            return self.func("func").map(Some);
        }
        let Word::Name(word) = self.word().clone() else { return Ok(None) };
        let Some(start) = STARTS.iter().find(|start| **start == word) else {
            return if self.is_func() { self.bare_func() } else { Ok(None) };
        };
        let (named, text) = (self.is_name(1), self.is_text(1));
        match *start {
            "group" if named => {
                self.next();
                let (name, at) = self.name("a name for the group")?;
                let inputs = self.inputs()?;
                if inputs.is_empty() {
                    return err(at.0, at.1, "say what the group holds, like group City name temp:int");
                }
                Ok(Some(Do::Group(name, inputs)))
            }
            "tool" if named => {
                self.next();
                self.func("tool").map(Some)
            }
            "agent" if named => {
                self.next();
                self.agent().map(Some)
            }
            "test" if text => {
                self.next();
                let name = self.plain_text()?;
                Ok(Some(Do::Test(name, self.block()?)))
            }
            page if text && PAGES.contains(&page) => {
                self.next();
                self.page(page).map(Some)
            }
            "serve" if named || self.sign_at(1) == Some("[") && self.is_tool_list() => {
                self.next();
                let ends = matches!(self.ahead(1).word, Word::NewLine | Word::Note(_) | Word::End);
                // "serve on,b" names two tools.
                if self.is_word("on") && !ends && self.sign_at(1) != Some(",") {
                    self.next();
                    return Ok(Some(Do::ServeOn(self.expr()?)));
                }
                self.names_of_tools().map(|tools| Some(Do::Serve(tools)))
            }
            _ if self.is_func() => self.bare_func(),
            _ => Ok(None),
        }
    }

    /// Whether this "serve [" is not serve[0] = 1.
    fn is_tool_list(&self) -> bool {
        let line = self.tokens[self.at + 2..].iter().take_while(|t| !matches!(t.word, Word::NewLine | Word::Note(_) | Word::End));
        let mut signs = line.filter_map(|t| if let Word::Sign(sign) = t.word { Some(sign) } else { None });
        signs.find(|sign| matches!(*sign, "[" | "]" | "=")) == Some("]") && !signs.any(|_| true)
    }

    fn names_of_tools(&mut self) -> Result<Vec<(String, Place)>> {
        let in_brackets = self.eat("[");
        let mut tools = Vec::new();
        while self.is_name(0) {
            tools.push(self.long_name("the name of a tool")?);
            self.eat(",");
        }
        if in_brackets {
            self.need("]")?;
        }
        Ok(tools)
    }

    /// In the agent syntax, a line at the left with others inside is a function.
    fn is_func(&self) -> bool {
        let is_end = |t: &Token| matches!(t.word, Word::NewLine | Word::End);
        let end = self.tokens[self.at..].iter().position(is_end).map_or(0, |end| end + self.at + 1);
        self.is_agent()
            && matches!(self.tokens.get(end), Some(Token { word: Word::Indent, .. }))
            && !self.is_word("parallel")
            && !matches!(self.sign_at(1), Some("=" | "." | "[" | "," | "+=" | ":"))
    }

    // Functions, pages and agents

    /// A function written without "func".
    fn bare_func(&mut self) -> Result<Option<Do>> {
        if let Word::Name(name) = self.word() {
            let instead = match name.as_str() {
                "fn" | "lambda" => "a function is its name and inputs, like double n:int -> int",
                "class" => "write group City name temp:int",
                "unless" => "write \"if not\"",
                "until" | "loop" => "write \"while\"",
                "match" | "switch" | "case" => "write \"if x==\" with a line for each value below",
                "with" => "nothing needs closing, so leave it out",
                _ => "",
            };
            if NOT_WORDS.contains(&name.as_str()) {
                return self.fail(format!("there is no \"{name}\"; {instead}")).short(format!("no {name}"));
            }
        }
        self.func("func").map(Some)
    }

    fn func(&mut self, word: &'static str) -> Result<Do> {
        let (name, name_at) = self.name("a function name")?;
        self.func_rest(word, name, name_at)
    }

    fn page(&mut self, word: &'static str) -> Result<Do> {
        let at = self.place();
        if matches!(&self.word(), Word::Value(Node { what: What::Mixed(..), .. })) {
            return self.fail(format!("write the address without quotes, like {word} /users/{{id:int}}")).short("address without quotes");
        }
        let path = self.plain_text()?;
        // {id is int} is {id:int}
        let mut name = String::new();
        let mut rest = path.as_str();
        while let Some((before, after)) = rest.split_once('{') {
            let (inside, after) = after.split_once('}').unwrap_or((after, ""));
            let parts = inside.split_once(" is ").or_else(|| inside.split_once(':'));
            let inside = parts.map_or(inside.to_string(), |(name, ty)| format!("{}:{}", name.trim(), ty.trim()));
            name += &format!("{before}{{{inside}}}");
            rest = after;
        }
        self.func_rest(word, name + rest, at)
    }

    fn func_rest(&mut self, word: &'static str, name: String, name_at: Place) -> Result<Do> {
        let inputs = self.inputs()?;
        let gives = if self.eat("->") { Some(self.ty()?) } else { None };
        let mut about = String::new();
        if self.is_agent() && self.is_text(0) {
            about = self.plain_text()?.trim().to_string();
        }
        let mut block = self.func_block(&mut about)?;
        // The last line of a function gives its value back.
        if let Some(line) = block.lines.iter_mut().rfind(|l| !matches!(l.what, Do::Note(_))) {
            if let Do::Bare(value) = &line.what {
                line.what = Do::Return(Some(value.clone()));
            }
        }
        Ok(Do::Func(Box::new(Func { word, name, name_at, inputs, gives, about, block })))
    }

    fn func_block(&mut self, about: &mut String) -> Result<Block> {
        let ends = matches!(self.ahead(1).word, Word::NewLine | Word::Note(_));
        if self.is_agent() && self.is(":") {
            return self.fail("leave out the \":\"; the lines of a function go below it").short("no : after the inputs");
        }
        if self.is_agent() || !(self.is(":") && ends) {
            return self.block();
        }
        let note = self.open_block()?;
        let (text, mut lines) = self.about();
        *about = text;
        lines.append(&mut self.lines(false));
        if lines.is_empty() {
            let at = self.place();
            lines.push(Line { what: Do::Word("pass"), at, gap: false, note: None });
        }
        Ok(Block { note, lines })
    }

    /// The lines at the start of a block that are only text, and the notes
    /// between them.
    fn about(&mut self) -> (String, Vec<Line>) {
        let (mut texts, mut notes) = (Vec::new(), Vec::new());
        loop {
            let start = self.at;
            let mut found = Vec::new();
            let mut keep = |note, at| found.push(Line { what: Do::Note(note), at, gap: false, note: None });
            loop {
                match self.word().clone() {
                    Word::OwnNote(note) => {
                        keep(note, self.place());
                        self.next();
                        self.next();
                    }
                    Word::Gap => {
                        self.next();
                    }
                    _ => break,
                }
            }
            let text = match self.word().clone() {
                Word::Value(Node { what: What::Text(text), .. }) => text,
                _ => String::new(),
            };
            let is_text = self.is_text(0) && matches!(self.word(), Word::Value(Node { what: What::Text(_), .. }));
            match (is_text, self.ahead(1).word.clone(), self.ahead(2).word.clone()) {
                (true, Word::NewLine, _) => {
                    self.at += 2;
                }
                (true, Word::Note(note), Word::NewLine) => {
                    keep(note, self.ahead(1).at);
                    self.at += 3;
                }
                _ => {
                    self.at = start;
                    return (texts.join("\n").trim().to_string(), notes);
                }
            }
            texts.push(text);
            notes.append(&mut found);
        }
    }

    fn agent(&mut self) -> Result<Do> {
        let (name, _) = self.name("a name for the agent")?;
        if self.is_agent() {
            let model_at = self.place();
            if !self.is_text(0) {
                return self.fail("say which model it uses, like agent helper claude-opus-5-6").short("agent name model tools \"text\"");
            }
            let model = self.plain_text()?;
            let rounds = self.number();
            // In the short syntax the token limit is written tokens=5000.
            let mut tokens = None;
            if matches!(self.word(), Word::Name(word) if word == "tokens") && self.sign_at(1) == Some("=") {
                self.next();
                self.next();
                tokens = self.number();
                if tokens.is_none() {
                    return self.fail("write the tokens as a whole number from 1 up, like tokens=100000");
                }
            }
            let start = self.at;
            let tools = self.names_of_tools()?;
            if self.tokens[start..self.at].iter().any(|t| matches!(t.word, Word::Sign(","))) {
                return err(model_at.0, model_at.1, "part the words of an agent line with spaces, not commas").short("no commas");
            }
            // A sentence in place of the model, with no other text behind it.
            if is_sentence(&model) && !self.is_text(0) {
                return err(model_at.0, model_at.1, format!("say which model it uses before the text, like agent {name} claude-opus-5-6 \"...\""))
                    .short("agent name model tools \"text\"");
            }
            let about = if self.is_text(0) { self.plain_text()?.trim().to_string() } else { String::new() };
            return Ok(Do::Agent(Box::new(Agent { name, model, model_at, rounds, tokens, tools, about })));
        }
        let at = self.place();
        if let Some(note) = self.open_block()? {
            self.notes.push(Line { what: Do::Note(note), at, gap: false, note: None });
        }
        let (about, mut notes) = self.about();
        self.notes.append(&mut notes);
        let mut agent = Agent { name, model: String::new(), model_at: at, rounds: None, tokens: None, tools: Vec::new(), about };
        while !matches!(self.word(), Word::Dedent | Word::End) {
            let at = self.place();
            let note = match self.word().clone() {
                Word::Gap => {
                    self.next();
                    continue;
                }
                Word::OwnNote(note) => {
                    self.next();
                    self.next();
                    Some(note)
                }
                _ => {
                    let (word, _) = self.name("\"model\", \"tools\", \"rounds\" or \"tokens\"")?;
                    self.need(":")?;
                    if word == "model" {
                        agent.model_at = self.place();
                        agent.model = self.plain_text()?.trim().to_string();
                    } else if word == "rounds" {
                        agent.rounds = self.number();
                        if agent.rounds.is_none() {
                            return self.fail("write the rounds as a whole number from 1 up, like rounds: 20");
                        }
                    } else if word == "tokens" {
                        agent.tokens = self.number();
                        if agent.tokens.is_none() {
                            return self.fail("write the tokens as a whole number from 1 up, like tokens: 100000");
                        }
                    } else {
                        agent.tools = self.names_of_tools()?;
                    }
                    self.end_line()?
                }
            };
            self.notes.extend(note.map(|note| Line { what: Do::Note(note), at, gap: false, note: None }));
        }
        if matches!(self.word(), Word::Dedent) {
            self.next();
        }
        Ok(Do::Agent(Box::new(agent)))
    }

    /// A limit of an agent, if a number comes next.
    fn number(&mut self) -> Option<(String, Place)> {
        let at = self.place();
        let Word::Value(Node { what: What::Number(number), .. }) = self.word().clone() else { return None };
        self.next();
        Some((number, at))
    }

    /// (name is str, temp is int = 5), or in the agent syntax: name temp:int=5
    fn inputs(&mut self) -> Result<Vec<Input>> {
        let mut inputs = Vec::new();
        if self.is("(") {
            return self.inputs_in_brackets();
        }
        while self.is_agent() && self.is_name(0) {
            inputs.push(self.input()?);
            if self.is(",") {
                return self.fail("part these with spaces, not commas").short("no commas: a b:int");
            }
        }
        Ok(inputs)
    }

    fn inputs_in_brackets(&mut self) -> Result<Vec<Input>> {
        self.need("(")?;
        let mut inputs = Vec::new();
        while !self.eat(")") {
            inputs.push(self.input()?);
            if !self.another(")") {
                self.need(")")?;
                break;
            }
        }
        Ok(inputs)
    }

    fn input(&mut self) -> Result<Input> {
        let (name, at) = self.name("an input name")?;
        if !self.is_agent() {
            self.need("is")?;
            let ty = self.ty()?;
            let value = if self.eat("=") { Some(self.expr()?) } else { None };
            return Ok(Input { name, at, ty, value });
        }
        if self.is("is") {
            return self.fail(format!("write the type after a \":\", like {name}:int")).short("is -> :");
        }
        let ty = if self.eat(":") { Some(self.ty()?) } else { None };
        let value = if self.eat("=") { Some(self.sign()?) } else { None };
        let ty = match (ty, &value) {
            (Some(ty), _) => ty,
            (None, None) => Type::Name("str".into(), at),
            (None, Some(value)) => match type_of(value) {
                Some(ty) => Type::Name(ty.into(), at),
                None => return err(at.0, at.1, format!("say what \"{name}\" is, like {name}:[int]=[]")).short(format!("{name} needs a type")),
            },
        };
        Ok(Input { name, at, ty, value })
    }

    fn ty(&mut self) -> Result<Type> {
        if self.is("(") {
            return Ok(Type::Group(self.inputs_in_brackets()?));
        }
        if self.is_agent() {
            if self.eat("[") {
                let of = self.ty()?;
                self.need("]")?;
                return Ok(Type::List(Box::new(of)));
            }
            if self.eat("{") {
                let key = self.ty()?;
                if !self.eat(",") {
                    self.eat(":");
                }
                let value = self.ty()?;
                self.need("}")?;
                return Ok(Type::Dict(Box::new(key), Box::new(value)));
            }
        }
        let (name, at) = self.long_name("a type")?;
        match name.as_str() {
            "list" if self.eat("[") => {
                let of = self.ty()?;
                self.need("]")?;
                Ok(Type::List(Box::new(of)))
            }
            "dict" if self.eat("[") => {
                let key = self.ty()?;
                self.eat(",");
                let value = self.ty()?;
                self.need("]")?;
                Ok(Type::Dict(Box::new(key), Box::new(value)))
            }
            _ => Ok(Type::Name(name, at)),
        }
    }

    // Blocks

    /// The end of the line above a block, up to its first line.
    fn open_block(&mut self) -> Result<Option<String>> {
        if !self.eat(":") && !self.is_agent() {
            return self.fail("this line needs \":\" at the end").short("missing :");
        }
        let note = self.end_line()?;
        if !matches!(self.word(), Word::Indent) {
            return self.fail("expected an indented line here");
        }
        self.next();
        Ok(note)
    }

    fn block(&mut self) -> Result<Block> {
        let ends = |token: &Token| matches!(token.word, Word::NewLine | Word::Note(_) | Word::End);
        if self.is(":") && !ends(self.ahead(1)) {
            self.next();
            if matches!(self.sign_at(0), Some("if" | "for" | "while" | "try")) {
                return self.fail("start a new line after \":\"");
            }
            return Ok(Block { note: None, lines: vec![self.line(false)?] });
        }
        if self.is("=") {
            return self.fail("use \"==\" to compare").short("= -> ==");
        }
        if self.is_agent() && !self.is(":") && !ends(self.ahead(0)) {
            return if self.is("-") { self.minus() } else { self.fail("expected the line to end here") };
        }
        let note = self.open_block()?;
        Ok(Block { note, lines: self.lines(false) })
    }

    /// Notes between a block on one line and its "else" go at the end of it.
    fn notes_into(&mut self, block: &mut Block, before: &[&str]) {
        let start = self.at;
        let (mut found, mut gap) = (Vec::new(), false);
        loop {
            let at = self.place();
            match self.word().clone() {
                Word::Gap => gap = true,
                Word::OwnNote(note) => {
                    self.next();
                    found.push(Line { what: Do::Note(note), at, gap: std::mem::take(&mut gap), note: None });
                }
                _ => break,
            }
            self.next();
        }
        if self.sign_at(0).is_some_and(|sign| before.contains(&sign)) {
            block.lines.append(&mut found);
        } else {
            self.at = start;
        }
    }

    fn if_rest(&mut self) -> Result<Do> {
        let condition = self.expr()?;
        if self.is_agent() && self.is("==") {
            self.next();
            return self.cases(condition);
        }
        let mut block = self.block()?;
        self.notes_into(&mut block, &["elif", "else"]);
        let at = self.place();
        let other = if self.eat("elif") {
            Otherwise::Elif(Box::new(Line { what: self.if_rest()?, at, gap: false, note: None }))
        } else if self.eat("else") {
            Otherwise::Else(self.block()?)
        } else {
            Otherwise::Nothing
        };
        Ok(Do::If(condition, block, other))
    }

    /// if op ==
    ///  '+: x = a + b
    ///  else: x = 0
    fn cases(&mut self, one: Node) -> Result<Do> {
        let mut cases: Vec<(Node, Place, Block)> = Vec::new();
        let mut last = Otherwise::Nothing;
        let at = self.place();
        let note = self.open_block()?;
        self.notes.extend(note.map(|note| Line { what: Do::Note(note), at, gap: false, note: None }));
        loop {
            let at = self.place();
            match self.word().clone() {
                Word::Dedent | Word::End => break,
                Word::Gap => {
                    self.next();
                }
                Word::OwnNote(note) => {
                    self.next();
                    self.next();
                    let note = Line { what: Do::Note(note), at, gap: false, note: None };
                    cases.last_mut().map_or(&mut self.notes, |(_, _, block)| &mut block.lines).push(note);
                }
                Word::Sign("else") => {
                    self.next();
                    last = Otherwise::Else(self.block()?);
                    if !matches!(self.word(), Word::Dedent | Word::End) {
                        return self.fail("\"else\" comes last");
                    }
                }
                _ => {
                    let value = self.level(0)?;
                    if matches!(value.what, What::Binary("|", ..)) || self.is(",") {
                        return self.fail("write one value for each line").short("one value a line");
                    }
                    if matches!(&value.what, What::Name(n) if n == "_") {
                        return self.fail("write \"else\" for the rest").short("_ -> else");
                    }
                    cases.push((value, at, self.block()?));
                }
            }
        }
        if matches!(self.word(), Word::Dedent) {
            self.next();
        }
        if cases.is_empty() {
            return err(at.0, at.1, "say what to compare it with, or what to do for each value on the lines below");
        }
        let mut made = None;
        for (value, at, block) in cases.into_iter().rev() {
            if let Some(what) = made {
                last = Otherwise::Elif(Box::new(Line { what, at: one.at, gap: false, note: None }));
            }
            let condition = Node { what: What::Compare(Box::new(one.clone()), vec![("==", value)]), at };
            made = Some(Do::If(condition, block, std::mem::replace(&mut last, Otherwise::Nothing)));
        }
        Ok(made.unwrap())
    }

    fn for_rest(&mut self, is_parallel: bool) -> Result<Do> {
        let names = self.loop_names()?;
        let over = match self.up_to()? {
            Some(over) => over,
            None => self.expr()?,
        };
        Ok(Do::For(Box::new(For { is_parallel, names, over, block: self.block()? })))
    }

    fn loop_names(&mut self) -> Result<Vec<Names>> {
        let mut found = Vec::new();
        loop {
            if self.eat("(") {
                let mut names = vec![self.name("a name for each item")?];
                while self.another(")") {
                    names.push(self.name("a name for each item")?);
                }
                self.need(")")?;
                found.push(Names { in_brackets: true, names });
            } else {
                found.push(Names { in_brackets: false, names: vec![self.name("a name for each item")?] });
            }
            if !self.eat(",") && !(self.is_agent() && (self.is_name(0) || self.is("("))) {
                return Ok(found);
            }
        }
    }

    /// What a loop goes over in "for i<n". None if it is written with "in".
    fn up_to(&mut self) -> Result<Option<Node>> {
        let at = self.place();
        if self.is_agent() && self.eat("<") {
            let end = self.level(0)?;
            let range = Node { what: What::Name("range".into()), at };
            return Ok(Some(Node { what: What::Call(Box::new(range), vec![Given::Value(end)]), at }));
        }
        self.need("in")?;
        Ok(None)
    }

    // Values

    /// Whether another value starts here, for a call without brackets.
    fn starts(&self) -> bool {
        let token = self.ahead(0);
        match token.word {
            Word::Name(_) | Word::Value(_) => true,
            Word::Sign("True" | "False" | "~" | "{") => true,
            Word::Sign("(" | "[") => token.spaced,
            Word::Sign("not") => self.sign_at(1) != Some("in"),
            _ => false,
        }
    }

    /// A value that is all of a line, or all that follows "=" or "return". In
    /// the agent syntax, a call needs no brackets there.
    fn value(&mut self) -> Result<Node> {
        if !self.is_agent() || !self.is_name(0) {
            return self.expr();
        }
        let start = self.at;
        if let Ok(called) = self.postfix() {
            if matches!(called.what, What::Name(_) | What::Field(..)) && self.ahead(0).spaced && self.starts() {
                let given = self.without_brackets()?;
                let at = called.at;
                return Ok(Node { what: What::Call(Box::new(called), given), at });
            }
        }
        self.at = start;
        self.expr()
    }

    /// Whether there is no space in what was read from `start`, other than
    /// between brackets.
    fn is_tight(&self, start: usize) -> bool {
        let mut depth = 0;
        self.tokens[start..self.at].iter().enumerate().all(|(i, token)| {
            let fits = i == 0 || depth > 0 || !token.spaced;
            match token.word {
                Word::Sign("(" | "[" | "{") => depth += 1,
                Word::Sign(")" | "]" | "}") => depth -= 1,
                _ => {}
            }
            fits
        })
    }

    /// The inputs of a call without brackets. None of them has a space of its
    /// own outside brackets and quotes, and the call ends where the line does.
    fn without_brackets(&mut self) -> Result<Vec<Given>> {
        let brackets = "put brackets around what the function is given, like f(a + 1) or f(a) + 1";
        let mut given = Vec::new();
        loop {
            let (start, at) = (self.at, self.place());
            let is_named = self.is_name(0) && self.sign_at(1) == Some("=") && !self.ahead(1).spaced;
            given.push(if is_named { self.given()? } else { Given::Value(self.choice()?) });
            if self.is("->") {
                return self.fail("put brackets around what the function is given, like f(x) -> int, or around the change, like f (x -> int)")
                    .short("f(x) -> int or f (x -> int)");
            }
            if !self.is_tight(start) {
                return err(at.0, at.1, brackets).short("brackets: f(a + 1) or f(a) + 1");
            }
            if self.eat(",") {
                continue;
            }
            if matches!(self.sign_at(0), Some("(" | "[")) && self.ahead(0).spaced {
                return self.fail("write a comma before this, like f a,[1]; to index, leave no space, like xs[0]").short("f a,[1] or xs[0]");
            }
            if !self.starts() {
                let ends = matches!(self.word(), Word::NewLine | Word::Note(_) | Word::End | Word::Dedent | Word::Sign(";"));
                if !ends {
                    return err(at.0, at.1, brackets).short("brackets: f(a + 1) or f(a) + 1");
                }
                return Ok(given);
            }
        }
    }

    /// a -1 could be one thing or two.
    fn minus<T>(&self) -> Result<T> {
        self.fail("write a - b or a-b to take away, and a,-b for two things").short("a - b, a-b or a,-b")
    }

    /// What a function is given, from here to ")".
    fn given_in_brackets(&mut self) -> Result<Vec<Given>> {
        let mut given = Vec::new();
        while !self.eat(")") {
            given.push(self.given()?);
            if !self.another(")") {
                self.need(")")?;
                break;
            }
        }
        Ok(given)
    }

    fn given(&mut self) -> Result<Given> {
        if self.is_name(0) && self.sign_at(1) == Some("=") {
            let (name, at) = self.name("a name")?;
            self.next();
            if name == "by" && self.eat(".") {
                return Ok(Given::By(self.name("a field name")?.0, at));
            }
            return Ok(Given::Named(name, self.expr()?, at));
        }
        self.expr().map(Given::Value)
    }

    fn expr(&mut self) -> Result<Node> {
        let mut value = self.choice()?;
        while self.is("->") {
            let at = self.next().at;
            value = Node { what: What::Convert(Box::new(value), self.ty()?), at };
        }
        Ok(value)
    }

    /// a if b else c
    fn choice(&mut self) -> Result<Node> {
        let value = self.or()?;
        if !self.is("if") {
            return Ok(value);
        }
        let at = self.next().at;
        let condition = self.or()?;
        if !self.eat("else") {
            return self.fail("say what it is otherwise, like: a if b else c").short("missing else");
        }
        let other = self.choice()?;
        Ok(Node { what: What::Choose(Box::new([value, condition, other])), at })
    }

    fn or(&mut self) -> Result<Node> {
        let mut left = self.and()?;
        while self.is("or") {
            let at = self.next().at;
            left = Node { what: What::Binary("or", Box::new(left), Box::new(self.and()?)), at };
        }
        Ok(left)
    }

    fn and(&mut self) -> Result<Node> {
        let mut left = self.not()?;
        while self.is("and") {
            let at = self.next().at;
            left = Node { what: What::Binary("and", Box::new(left), Box::new(self.not()?)), at };
        }
        Ok(left)
    }

    fn not(&mut self) -> Result<Node> {
        if !self.is("not") {
            return self.compare();
        }
        let at = self.next().at;
        Ok(Node { what: What::Not(Box::new(self.not()?)), at })
    }

    fn compare(&mut self) -> Result<Node> {
        let left = self.level(0)?;
        let at = self.place();
        let is_in = self.is("in");
        if is_in || self.is("not") && self.sign_at(1) == Some("in") {
            self.at += if is_in { 1 } else { 2 };
            let sign = if is_in { "in" } else { "not in" };
            return Ok(Node { what: What::Compare(Box::new(left), vec![(sign, self.level(0)?)]), at });
        }
        let mut others = Vec::new();
        while let Some(sign) = COMPARE.iter().find(|sign| self.is(sign)) {
            let ends = |count| matches!(self.ahead(count).word, Word::NewLine | Word::Note(_));
            // The cases are on the lines below.
            if self.is_agent() && *sign == "==" && (ends(1) || self.sign_at(1) == Some(":") && ends(2)) {
                break;
            }
            self.next();
            others.push((*sign, self.level(0)?));
        }
        Ok(if others.is_empty() { left } else { Node { what: What::Compare(Box::new(left), others), at } })
    }

    fn level(&mut self, level: usize) -> Result<Node> {
        let Some(signs) = LEVELS.get(level) else { return self.sign() };
        let mut left = self.level(level + 1)?;
        while let Some(sign) = signs.iter().find(|sign| self.is(sign)) {
            if self.is_agent() && *sign == "-" && self.ahead(0).spaced && !self.ahead(1).spaced {
                return self.minus();
            }
            let at = self.next().at;
            left = Node { what: What::Binary(sign, Box::new(left), Box::new(self.level(level + 1)?)), at };
        }
        Ok(left)
    }

    fn sign(&mut self) -> Result<Node> {
        for sign in ["-", "~"] {
            if self.is(sign) {
                let at = self.next().at;
                return Ok(Node { what: What::Sign(sign, Box::new(self.sign()?)), at });
            }
        }
        let base = self.postfix()?;
        if !self.is("**") {
            return Ok(base);
        }
        let at = self.next().at;
        Ok(Node { what: What::Power(Box::new(base), Box::new(self.sign()?)), at })
    }

    fn postfix(&mut self) -> Result<Node> {
        let mut value = self.atom()?;
        while matches!(self.sign_at(0), Some("." | "[" | "(")) && !(self.is_agent() && self.ahead(0).spaced) {
            let can_call = matches!(value.what, What::Name(_) | What::Field(..));
            if self.is("(") && !can_call {
                break;
            }
            let at = self.place();
            if self.eat("(") {
                let at = value.at;
                value = Node { what: What::Call(Box::new(value), self.given_in_brackets()?), at };
            } else if self.eat(".") {
                let (name, at) = self.name("a name after \".\"")?;
                value = Node { what: What::Field(Box::new(value), name), at };
            } else {
                self.next();
                let from = if self.is(":") { None } else { Some(Box::new(self.expr()?)) };
                let what = if self.eat(":") {
                    let to = if matches!(self.sign_at(0), Some("]" | ":")) { None } else { Some(Box::new(self.expr()?)) };
                    if self.eat(":") {
                        self.need("-")?;
                        let is_one = matches!(self.next().word, Word::Value(Node { what: What::Number(n), .. }) if n == "1");
                        if !is_one || from.is_some() || to.is_some() {
                            return err(at.0, at.1, "a part has a start and an end, like [1:3], and no step").short("no step in [a:b]");
                        }
                        What::Backwards(Box::new(value))
                    } else {
                        What::Slice(Box::new(value), from, to)
                    }
                } else {
                    What::Index(Box::new(value), from.unwrap())
                };
                self.need("]")?;
                value = Node { what, at };
            }
        }
        Ok(value)
    }

    fn atom(&mut self) -> Result<Node> {
        let at = self.place();
        let made = |what| Ok(Node { what, at });
        match self.word().clone() {
            Word::Value(node) => {
                self.next();
                Ok(node)
            }
            Word::Name(name) => {
                self.next();
                made(What::Name(name))
            }
            Word::Sign(word @ ("True" | "False")) => {
                self.next();
                made(What::Word(word))
            }
            Word::Sign("(") => {
                self.next();
                if self.is_name(0) && self.sign_at(1) == Some("=") {
                    return made(What::Group(self.group()?));
                }
                let inner = self.expr()?;
                if !self.eat(")") {
                    return self.fail("expected \")\" here; a group gives each value a name, like (x=1 y=2)").short("missing ), or a group: (x=1 y=2)");
                }
                Ok(inner)
            }
            Word::Sign("[") => {
                self.next();
                let mut items = Vec::new();
                while !self.eat("]") {
                    let item = self.expr()?;
                    if items.is_empty() && self.is("for") {
                        return made(self.each(None, item, "]")?);
                    }
                    items.push(item);
                    if !self.another("]") {
                        self.need("]")?;
                        break;
                    }
                }
                made(What::List(items))
            }
            Word::Sign("{") => {
                self.next();
                let mut items = Vec::new();
                while !self.eat("}") {
                    let key = self.expr()?;
                    if !self.eat(":") {
                        return self.fail("a dict has a key and a value for each thing, like {\"a\":1}").short("expected key:value");
                    }
                    let value = self.expr()?;
                    if items.is_empty() && self.is("for") {
                        return made(self.each(Some(key), value, "}")?);
                    }
                    items.push((key, value));
                    if !self.another("}") {
                        self.need("}")?;
                        break;
                    }
                }
                made(What::Dict(items))
            }
            _ => self.fail("expected a value here").short("expected a value"),
        }
    }

    fn group(&mut self) -> Result<Vec<(String, Node)>> {
        let mut values = Vec::new();
        while !self.eat(")") {
            let name = self.name("a name for the value")?.0;
            self.need("=")?;
            values.push((name, self.expr()?));
            if !self.another(")") {
                self.need(")")?;
                break;
            }
        }
        Ok(values)
    }

    fn each(&mut self, key: Option<Node>, item: Node, end: &str) -> Result<What> {
        self.need("for")?;
        let names = self.loop_names()?;
        let over = match self.up_to()? {
            Some(over) => over,
            None => self.or()?,
        };
        let only = if self.eat("if") { Some(self.or()?) } else { None };
        self.need(end)?;
        Ok(What::Each(Box::new(Each { key, item, names, over, only })))
    }
}

/// The type of a value that shows it.
pub fn type_of(value: &Node) -> Option<&'static str> {
    Some(match &value.what {
        What::Number(n) if n.starts_with("0x") || n.starts_with("0X") => "int",
        What::Number(n) if n.contains(['.', 'e', 'E']) => "float",
        What::Number(_) => "int",
        What::Sign("-", inner) if matches!(inner.what, What::Number(_)) => return type_of(inner),
        What::Text(_) => "str",
        What::Word(_) => "bool",
        _ => return None,
    })
}
