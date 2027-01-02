use std::rc::Rc;

use crate::ast::*;
use crate::error::{Error, Result, Short, err};
use crate::lexer::{Piece, Tok, Token};

/// Read the whole program. A line that can't be read is noted and skipped, so
/// that all such lines are reported at once.
pub fn parse(tokens: Vec<Token>) -> std::result::Result<Program, Vec<Error>> {
    let mut p = Parser { tokens, at: 0, named_types: Vec::new(), before: Vec::new(), errors: Vec::new() };
    let mut program = Program::default();
    // A text at the top says what the file is for.
    p.about();
    while p.peek() != &Tok::End {
        if p.peek() == &Tok::Dedent {
            // Left over from a block that was skipped.
            p.next();
            continue;
        }
        let read = if p.peek() == &Tok::Sym("func") || p.starts("tool") {
            p.func().map(|f| program.funcs.push(Rc::new(f)))
        } else if p.starts("group") {
            p.record().map(|r| program.records.push(r))
        } else if p.starts("agent") {
            p.agent().map(|a| program.agents.push(a))
        } else if p.is_page() {
            p.page().map(|page| program.pages.push(Rc::new(page)))
        } else if p.is_serve_on() {
            p.serve_on().map(|s| program.main.push(s))
        } else if p.is_serve() {
            p.serve().map(|s| program.main.push(s))
        } else if p.is_test() {
            p.test().map(|t| program.tests.push(Rc::new(t)))
        } else if p.peek() == &Tok::Sym("import") {
            p.import().map(|found| program.imports.extend(found))
        } else {
            p.stmt_into(&mut program.main)
        };
        p.note(read);
    }
    program.named_types = p.named_types;
    if p.errors.is_empty() { Ok(program) } else { Err(p.errors) }
}

/// The words that start a page, and what each is called on the web.
const METHODS: [(&str, &str); 5] = [("page", "GET"), ("post", "POST"), ("put", "PUT"), ("patch", "PATCH"), ("delete", "DELETE")];

/// Take the inputs out of an address like "/users/{id is int}".
fn address(path: &str, word: &str, line: usize, col: usize) -> Result<(String, Vec<(String, Type)>)> {
    if !path.starts_with('/') {
        return err(line, col, format!("an address starts with \"/\", like {word} \"/{path}\"")).short("address starts with /");
    }
    if path.contains(['?', '#']) {
        let msg = format!("leave out the \"?\" and what follows; more inputs go in brackets, like {word} \"/search\"(q is str)");
        return err(line, col, msg).short("inputs go in brackets after the address");
    }
    if path.len() > 1 && path.ends_with('/') {
        return err(line, col, "leave out the \"/\" at the end").short("no / at the end");
    }
    let mut params: Vec<(String, Type)> = Vec::new();
    let mut out = String::new();
    let parts: Vec<&str> = path[1..].split('/').collect();
    for (i, part) in parts.iter().enumerate() {
        out.push('/');
        if part.is_empty() && path.len() > 1 {
            return err(line, col, "there is nothing between two \"/\" in this address").short("// in address");
        }
        if part.contains(['%', '\\']) || part.contains(char::is_control) || matches!(*part, "." | "..") {
            return err(line, col, format!("{part:?} can't be part of an address; write its letters as they are")).short(format!("address: no {part:?}"));
        }
        if !part.contains(['{', '}']) {
            let other = part.strip_prefix(':').or_else(|| part.strip_prefix('<')?.strip_suffix('>'));
            if let Some(name) = other {
                let name = name.rsplit(':').next().unwrap_or(name);
                return err(line, col, format!("write {{{name}}} instead of {part}")).short(format!("{part} -> {{{name}}}"));
            }
            out += part;
            continue;
        }
        let inside = part.strip_prefix('{').and_then(|p| p.strip_suffix('}')).filter(|p| !p.contains(['{', '}']));
        let Some(inside) = inside else {
            let msg = "a {...} in an address stands for all that is between two \"/\"; take that text apart in the page";
            return err(line, col, msg).short("{...} is a whole part of the address");
        };
        if let Some((name, ty)) = inside.split_once(':') {
            let (name, ty) = (name.trim(), ty.trim());
            return err(line, col, format!("write {{{name} is {ty}}}, not {{{inside}}}")).short(format!("{{{inside}}} -> {{{name} is {ty}}}"));
        }
        let (name, ty) = inside.split_once(" is ").map_or((inside.trim(), "str"), |(name, ty)| (name.trim(), ty.trim()));
        let rest = name.strip_suffix("...");
        let name = rest.unwrap_or(name);
        let is_name = crate::lexer::lex(name, 0).is_ok_and(|t| matches!(t.first(), Some(Token { tok: Tok::Name(n), .. }) if n == name));
        if !is_name {
            return err(line, col, format!("{{{inside}}} needs a name, like {{id is int}}")).short(format!("{{{inside}}}: bad name"));
        }
        let ty = match ty {
            "int" => Type::Int,
            "float" => Type::Float,
            "str" => Type::Str,
            _ => return err(line, col, format!("a part of an address is an int, a float or a str, not {ty}")).short(format!("address: no {ty}")),
        };
        if rest.is_some() && (i + 1 < parts.len() || ty != Type::Str) {
            return err(line, col, format!("{{{name}...}} takes the rest of the address as a str, so it goes last")).short(format!("{{{name}...}} goes last"));
        }
        params.push((name.to_string(), ty));
        out += &format!("{{{name}{}}}", if rest.is_some() { "..." } else { "" });
    }
    Ok((out, params))
}

struct Parser {
    tokens: Vec<Token>,
    at: usize,
    named_types: Vec<(String, usize, usize)>,
    /// Statements that come before the one being read.
    before: Vec<Stmt>,
    errors: Vec<Error>,
}

impl Parser {
    fn peek(&self) -> &Tok {
        &self.tokens[self.at].tok
    }

    fn here(&self) -> (usize, usize) {
        (self.tokens[self.at].line, self.tokens[self.at].col)
    }

    fn fail<T>(&self, msg: impl Into<String>) -> Result<T> {
        let (line, col) = self.here();
        err(line, col, msg)
    }

    /// Whether this line ends with ":".
    fn opens_block(&self) -> bool {
        let line = self.tokens[self.at..].iter().take_while(|t| t.tok != Tok::Newline && t.tok != Tok::End);
        line.last().is_some_and(|t| t.tok == Tok::Sym(":"))
    }

    /// Keep a mistake and move on to the next line that can be read.
    fn note(&mut self, read: Result<()>) {
        let Err(error) = read else { return };
        self.errors.push(error);
        self.skip_line();
        // The rest of an "if" that could not be read goes with it.
        while matches!(self.peek(), Tok::Sym("else" | "elif" | "except")) {
            self.skip_line();
        }
    }

    /// Skip the rest of this line and the indented lines that belong to it.
    fn skip_line(&mut self) {
        while !matches!(self.peek(), Tok::Newline | Tok::End | Tok::Dedent | Tok::Indent) {
            self.next();
        }
        if self.peek() == &Tok::Newline {
            self.next();
        }
        self.skip_block();
    }

    fn skip_block(&mut self) {
        let mut depth = 0;
        while self.peek() == &Tok::Indent || depth > 0 && self.peek() != &Tok::End {
            match self.next() {
                Tok::Indent => depth += 1,
                Tok::Dedent => depth -= 1,
                _ => {}
            }
        }
    }

    fn next(&mut self) -> Tok {
        let tok = self.tokens[self.at].tok.clone();
        if self.at + 1 < self.tokens.len() {
            self.at += 1;
        }
        tok
    }

    fn eat(&mut self, sym: &'static str) -> bool {
        let found = self.peek() == &Tok::Sym(sym);
        if found {
            self.next();
        }
        found
    }

    fn expect(&mut self, sym: &'static str) -> Result<()> {
        if self.eat(sym) { Ok(()) } else { self.fail(format!("expected \"{sym}\" here")) }
    }

    fn name(&mut self, what: &str) -> Result<String> {
        match self.peek().clone() {
            Tok::Name(n) => {
                self.next();
                Ok(n)
            }
            _ => self.fail(format!("expected {what} here")),
        }
    }

    fn type_name(&mut self) -> Result<Type> {
        let (line, col) = self.here();
        if self.peek() == &Tok::Sym("(") {
            let (fields, defaults) = self.params()?;
            if fields.is_empty() {
                return err(line, col, "a group needs at least one value");
            }
            if defaults.iter().any(Option::is_some) {
                return err(line, col, "only a group with a name can fill in values; write group Name(...)");
            }
            return Ok(Type::Group(fields));
        }
        match self.name("a type")?.as_str() {
            "int" => Ok(Type::Int),
            "float" => Ok(Type::Float),
            "bool" => Ok(Type::Bool),
            "str" => Ok(Type::Str),
            "list" => {
                if !self.eat("[") {
                    return self.fail("say what the list holds, like list[int]");
                }
                let of = self.type_name()?;
                self.expect("]")?;
                Ok(Type::list(of))
            }
            "dict" => {
                if !self.eat("[") {
                    return self.fail("say what the dict holds, like dict[str, int]").short("dict -> dict[str, int]");
                }
                let (line, col) = self.here();
                let key = self.type_name()?;
                if !matches!(key, Type::Int | Type::Str) {
                    return err(line, col, format!("a dict is looked up by an int or a str, not {}", key.a()));
                }
                if !self.eat(",") {
                    return self.fail(format!("say what each {} leads to, like dict[{0}, int]", key.name()));
                }
                let value = self.type_name()?;
                self.expect("]")?;
                Ok(Type::dict(key, value))
            }
            other => {
                let name = self.from_file(other.to_string())?;
                self.named_types.push((name.clone(), line, col));
                Ok(Type::Record(name))
            }
        }
    }

    /// The rest of a name like helpers.City.
    fn from_file(&mut self, name: String) -> Result<String> {
        if self.eat(".") { Ok(format!("{name}.{}", self.name("a name")?)) } else { Ok(name) }
    }

    /// Starts with "func" or "tool".
    fn func(&mut self) -> Result<Func> {
        let (line, col) = self.here();
        let is_tool = self.next() != Tok::Sym("func");
        let name = self.name("a function name")?;
        let (params, defaults) = self.params()?;
        let returns = if self.eat("->") { Some(self.type_name()?) } else { None };
        let (about, body) = if self.open_block()? { (self.about(), self.lines()) } else { (String::new(), self.one_line()?) };
        Ok(Func { name, is_tool, page: None, about, params, defaults, returns, body, line, col })
    }

    /// page "/hello/{name}": or post, put, patch and delete. On their own these
    /// words are ordinary names.
    fn is_page(&self) -> bool {
        let next = self.tokens.get(self.at + 1).map(|t| &t.tok);
        matches!(self.peek(), Tok::Name(n) if METHODS.iter().any(|(word, _)| word == n))
            && matches!(next, Some(Tok::Str(_) | Tok::Mixed(_) | Tok::Html(_)))
    }

    /// page "/users/{id is int}"(loud is bool = False) -> User:
    fn page(&mut self) -> Result<Func> {
        let (line, col) = self.here();
        let word = self.name("\"page\"")?;
        let method = METHODS.iter().find(|(known, _)| *known == word).unwrap().1;
        let place = self.here();
        let Tok::Str(path) = self.next() else {
            return err(place.0, place.1, "leave out the letter before the address; it takes {name} without one").short("no f before the address");
        };
        let (path, mut params) = address(&path, &word, place.0, place.1)?;
        let mut defaults = vec![None; params.len()];
        if self.peek() == &Tok::Sym("(") {
            let (more, others) = self.params()?;
            params.extend(more);
            defaults.extend(others);
        }
        let returns = if self.eat("->") { Some(self.type_name()?) } else { None };
        let body = if self.open_block()? {
            self.about();
            self.lines()
        } else {
            self.one_line()?
        };
        let name = format!("{word} {path}");
        Ok(Func { name, page: Some(Page { method, path }), params, defaults, returns, body, line, col, ..Default::default() })
    }

    /// serve on 8080
    fn is_serve_on(&self) -> bool {
        self.starts("serve") && matches!(self.tokens.get(self.at + 1).map(|t| &t.tok), Some(Tok::Name(on)) if on == "on")
    }

    fn serve_on(&mut self) -> Result<Stmt> {
        let (line, col) = self.here();
        self.next();
        self.next();
        if matches!(self.peek(), Tok::Newline | Tok::End) {
            return self.fail("say where, like serve on 8080").short("serve on 8080");
        }
        let place = self.expr()?;
        self.end_line()?;
        Ok(Stmt { kind: StmtKind::ServeOn(place), line, col })
    }

    /// test "adding": and its lines. On its own the word is an ordinary name.
    fn is_test(&self) -> bool {
        let next = self.tokens.get(self.at + 1).map(|t| &t.tok);
        matches!(self.peek(), Tok::Name(n) if n == "test") && matches!(next, Some(Tok::Str(_)))
    }

    fn test(&mut self) -> Result<Func> {
        let (line, col) = self.here();
        self.next();
        let Tok::Str(name) = self.next() else { unreachable!("looked at in is_test") };
        let body = self.block()?;
        Ok(Func { name, body, line, col, ..Default::default() })
    }

    /// import helpers, shapes
    fn import(&mut self) -> Result<Vec<Named>> {
        self.next();
        let mut found = Vec::new();
        loop {
            let (line, col) = self.here();
            if let Tok::Str(name) = self.peek() {
                let name = name.trim_end_matches(".ria").trim_end_matches(".ri");
                return self.fail(format!("leave out the quotes, like import {name}")).short(format!("import {name}"));
            }
            found.push(Named { name: self.name("the name of a file")?, line, col });
            if self.peek() == &Tok::Sym(".") {
                return self.fail("a file is imported by its name alone, and has to be in the same folder").short("import takes one name");
            }
            if !self.eat(",") {
                self.end_line()?;
                return Ok(found);
            }
        }
    }

    /// Lines at the top of a block that are only text, joined together.
    fn about(&mut self) -> String {
        let mut lines = Vec::new();
        while let (Tok::Str(text), Some(Tok::Newline)) = (self.peek().clone(), self.tokens.get(self.at + 1).map(|t| &t.tok)) {
            self.next();
            self.next();
            lines.push(text);
        }
        lines.join("\n").trim().to_string()
    }

    /// agent helper:
    ///     "What it is told first."
    ///     model: "claude-opus-5-6"
    ///     tools: [weather]
    fn agent(&mut self) -> Result<Agent> {
        let (line, col) = self.here();
        self.next();
        let name = self.name("a name for the agent")?;
        if !self.open_block()? {
            return self.fail("start a new line after \":\"");
        }
        let mut agent = Agent { name, about: self.about(), model: String::new(), tools: Vec::new(), rounds: 0, tokens: 0, line, col };
        let before = self.errors.len();
        let mut seen = Vec::new();
        while !matches!(self.peek(), Tok::Dedent | Tok::End) {
            let read = self.agent_setting(&mut agent, &mut seen);
            self.note(read);
        }
        if self.peek() == &Tok::Dedent {
            self.next();
        }
        if agent.model.is_empty() && self.errors.len() == before {
            let msg = format!("say which model \"{}\" uses, like model: \"claude-opus-5-6\"", agent.name);
            // The block was read to its end, so there is nothing to skip.
            self.errors.extend(err::<()>(line, col, msg).short("missing model: \"claude-opus-5-6\"").err());
        }
        Ok(agent)
    }

    fn agent_setting(&mut self, agent: &mut Agent, seen: &mut Vec<String>) -> Result<()> {
        let (line, col) = self.here();
        let word = self.name("\"model\", \"tools\", \"rounds\" or \"tokens\"")?;
        if !matches!(word.as_str(), "model" | "tools" | "rounds" | "tokens") {
            return err(line, col, format!("an agent has \"model\", \"tools\", \"rounds\" and \"tokens\", not \"{word}\""))
                .short(format!("agent has model, tools, rounds, tokens; no {word}"));
        }
        if seen.contains(&word) {
            return err(line, col, format!("this agent already has \"{word}\"")).short(format!("{word} twice"));
        }
        if !self.eat(":") {
            return self.fail(format!("write \":\" after \"{word}\"")).short(format!("missing : after {word}"));
        }
        if word == "tools" {
            agent.tools = self.tool_names()?;
        } else if word == "rounds" {
            match self.peek().clone() {
                Tok::Int(rounds) if rounds > 0 => {
                    self.next();
                    agent.rounds = rounds;
                }
                _ => {
                    return err(line, col, "write the rounds as a whole number from 1 up, like rounds: 20").short("rounds: 20");
                }
            }
        } else if word == "tokens" {
            match self.peek().clone() {
                Tok::Int(tokens) if tokens > 0 => {
                    self.next();
                    agent.tokens = tokens;
                }
                _ => {
                    return err(line, col, "write the tokens as a whole number from 1 up, like tokens: 100000").short("tokens: 100000");
                }
            }
        } else {
            match self.peek().clone() {
                Tok::Str(model) if !model.trim().is_empty() => {
                    self.next();
                    agent.model = model.trim().to_string();
                }
                _ => {
                    return err(line, col, "write the model as text, like model: \"claude-opus-5-6\"")
                        .short("model: \"claude-opus-5-6\"");
                }
            }
        }
        seen.push(word);
        self.end_line()
    }

    /// [weather, news]
    fn tool_names(&mut self) -> Result<Vec<Named>> {
        if !self.eat("[") {
            return self.fail("write the tools in square brackets, like [weather]").short("tools go in [ ]");
        }
        let mut names = Vec::new();
        while !self.eat("]") {
            let (line, col) = self.here();
            let name = self.name("the name of a tool")?;
            let name = self.from_file(name)?;
            names.push(Named { name, line, col });
            if !self.eat(",") {
                self.expect("]")?;
                break;
            }
        }
        Ok(names)
    }

    /// "serve [...]" and nothing after it. Otherwise "serve" is an ordinary
    /// name, as in serve[0] = 1.
    fn is_serve(&self) -> bool {
        let rest = &self.tokens[self.at..];
        if !matches!(rest, [Token { tok: Tok::Name(n), .. }, Token { tok: Tok::Sym("["), .. }, ..] if n == "serve") {
            return false;
        }
        let end = rest.iter().position(|t| matches!(t.tok, Tok::Newline | Tok::End)).unwrap_or(rest.len());
        let line = &rest[2..end];
        let inside = line.split_last().filter(|(last, _)| last.tok == Tok::Sym("]"));
        inside.is_some_and(|(_, inside)| !inside.iter().any(|t| matches!(t.tok, Tok::Sym("[" | "]" | "="))))
    }

    fn serve(&mut self) -> Result<Stmt> {
        let (line, col) = self.here();
        self.next();
        let tools = self.tool_names()?;
        if tools.is_empty() {
            return err(line, col, "say which tools, like: serve [weather]").short("serve needs tools");
        }
        self.end_line()?;
        Ok(Stmt { kind: StmtKind::Serve(tools), line, col })
    }

    /// This word followed by a name, as in "group City". On its own the word is
    /// an ordinary name.
    fn starts(&self, word: &str) -> bool {
        let next = self.tokens.get(self.at + 1).map(|t| &t.tok);
        matches!(self.peek(), Tok::Name(n) if n == word) && matches!(next, Some(Tok::Name(_)))
    }

    /// The start of a statement that people write in other languages.
    fn foreign_word(&self) -> Result<()> {
        if self.peek() == &Tok::Sym("def") {
            return self.fail("use \"func\" to start a function, not \"def\"").short("def -> func");
        }
        let Tok::Name(word) = self.peek() else { return Ok(()) };
        let next = self.tokens.get(self.at + 1).map(|t| &t.tok);
        let word = word.as_str();
        match (word, next) {
            ("define" | "struct", Some(Tok::Name(_))) => {
                self.fail(format!("use \"group\" instead of \"{word}\"")).short(format!("{word} -> group"))
            }
            ("class", Some(Tok::Name(_))) => self
                .fail("use \"group\" instead of \"class\", like: group City(name is str)")
                .short("class -> group City(name is str)"),
            ("function" | "fn" | "fun", Some(Tok::Name(_))) => {
                self.fail(format!("use \"func\" to start a function, not \"{word}\"")).short(format!("{word} -> func"))
            }
            ("from", Some(Tok::Name(file))) if crate::files::instead(file).is_some() => {
                let instead = crate::files::instead(file).unwrap();
                self.fail(format!("there is no \"{file}\" to import; {instead}")).short(format!("no {file}; {instead}"))
            }
            ("from", Some(Tok::Name(file))) => self
                .fail(format!("write \"import {file}\", and use what is in it as {file}.name"))
                .short(format!("from -> import {file}")),
            ("let" | "var" | "const", Some(Tok::Name(name))) => {
                self.fail(format!("leave out \"{word}\"; write {name} = ...")).short(format!("drop {word}"))
            }
            ("serve", Some(Tok::Name(name))) if name != "on" => {
                self.fail(format!("write the tools in square brackets, like: serve [{name}]")).short(format!("serve [{name}]"))
            }
            ("serve", Some(Tok::Int(_) | Tok::Str(_))) => self.fail("write \"serve on\", like serve on 8080").short("serve on 8080"),
            ("page" | "post" | "put" | "patch" | "delete", Some(Tok::Sym("/"))) if self.opens_block() => {
                self.fail(format!("put the address in quotes, like {word} \"/hello\":")).short("address needs quotes")
            }
            ("get" | "route" | "path", Some(Tok::Str(_))) => {
                self.fail(format!("write \"page\" instead of \"{word}\"")).short(format!("{word} -> page"))
            }
            ("print", Some(Tok::Str(_) | Tok::Mixed(_) | Tok::Html(_) | Tok::Int(_) | Tok::Float(_) | Tok::Name(_))) => {
                self.fail("put brackets around it, like print(\"a\")").short("print needs brackets")
            }
            ("global" | "nonlocal", Some(Tok::Name(name))) => self
                .fail(format!("a function can't change \"{name}\" outside it; take it as an input and return the new value"))
                .short(format!("no {word}; return the new value")),
            ("match" | "switch", Some(Tok::Name(_) | Tok::Str(_) | Tok::Int(_))) => {
                self.fail(format!("use \"if\" and \"elif\" instead of \"{word}\"")).short(format!("{word} -> if, elif"))
            }
            ("async", Some(Tok::Sym(_) | Tok::Name(_))) => {
                self.fail("leave out \"async\"; lines under \"parallel:\" run at the same time").short("no async; use parallel:")
            }
            ("await", Some(Tok::Name(_))) => self.fail("leave out \"await\"").short("drop await"),
            ("yield", Some(Tok::Name(_) | Tok::Str(_) | Tok::Int(_) | Tok::Sym("(" | "[" | "{"))) => {
                self.fail("there is no \"yield\"; put the values in a list and return that").short("no yield; return a list")
            }
            ("raise" | "throw", Some(Tok::Name(_) | Tok::Str(_) | Tok::Newline)) => {
                self.fail(format!("use fail(\"what went wrong\") instead of \"{word}\"")).short(format!("{word} -> fail(\"...\")"))
            }
            ("del", Some(Tok::Name(name))) => {
                self.fail(format!("use pop to take something out, like {name}.pop(1)")).short(format!("del -> {name}.pop(...)"))
            }
            ("with", Some(Tok::Name(_))) => {
                self.fail("there is no \"with\"; file.read and file.write open and close files themselves").short("no with; file.read(path)")
            }
            _ => Ok(()),
        }
    }

    /// group City(name is str, temp is int)
    fn record(&mut self) -> Result<Record> {
        let (line, col) = self.here();
        self.next();
        let name = self.name("a name for the type")?;
        let (fields, defaults) = self.params()?;
        self.end_line()?;
        Ok(Record { name, fields, defaults, line, col })
    }

    /// (name is type, name is type = value)
    fn params(&mut self) -> Result<(Vec<(String, Type)>, Vec<Option<Expr>>)> {
        self.expect("(")?;
        let mut params: Vec<(String, Type)> = Vec::new();
        let mut defaults: Vec<Option<Expr>> = Vec::new();
        while !self.eat(")") {
            let (line, col) = self.here();
            let param = self.name("an input name")?;
            if self.peek() == &Tok::Sym(":") {
                let kind = match self.tokens.get(self.at + 1).map(|t| &t.tok) {
                    Some(Tok::Name(n)) => n.clone(),
                    _ => "int".to_string(),
                };
                return self
                    .fail(format!("write \"{param} is {kind}\", not \"{param}: {kind}\""))
                    .short(format!("{param}: {kind} -> {param} is {kind}"));
            }
            if !self.eat("is") {
                return self.fail(format!("say what \"{param}\" is, like \"{param} is int\""));
            }
            let ty = self.type_name()?;
            let default = if self.eat("=") { Some(self.plain_value(&param)?) } else { None };
            if let (None, Some(Some(_))) = (&default, defaults.last()) {
                let before = &params.last().unwrap().0;
                let msg = format!("\"{param}\" needs a value to fall back on too, because \"{before}\" before it has one");
                return err(line, col, msg).short(format!("{param} needs a default, or put it before {before}"));
            }
            params.push((param, ty));
            defaults.push(default);
            if !self.eat(",") {
                self.expect(")")?;
                break;
            }
        }
        Ok((params, defaults))
    }

    /// What an input is when it is left out: a value that is written out in full.
    fn plain_value(&mut self, param: &str) -> Result<Expr> {
        let (line, col) = self.here();
        let value = self.expr()?;
        if !is_plain(&value) {
            let msg = format!("what \"{param}\" falls back on has to be a plain value, like 0, \"\" or []");
            return err(line, col, msg).short(format!("default of {param}: plain value only"));
        }
        Ok(value)
    }

    /// A ":" followed by indented lines.
    fn block(&mut self) -> Result<Vec<Stmt>> {
        if self.open_block()? { Ok(self.lines()) } else { self.one_line() }
    }

    /// What follows the ":" on the same line.
    fn one_line(&mut self) -> Result<Vec<Stmt>> {
        if matches!(self.peek(), Tok::Sym("if" | "for" | "while" | "try")) {
            return self.fail("start a new line after \":\"");
        }
        let mut body = Vec::new();
        self.stmt_into(&mut body)?;
        Ok(body)
    }

    /// The ":" and the step to the right after it. False if the block is on the
    /// same line.
    fn open_block(&mut self) -> Result<bool> {
        match self.peek() {
            Tok::Sym("{") => {
                return self.fail("use \":\" and indented lines instead of \"{\"").short("{ -> : and indent");
            }
            Tok::Newline => return self.fail("this line needs \":\" at the end").short("missing :"),
            Tok::Sym("=") => return self.fail("use \"==\" to compare").short("= -> =="),
            _ => self.expect(":")?,
        }
        if self.peek() != &Tok::Newline {
            return Ok(false);
        }
        self.next();
        if self.peek() != &Tok::Indent {
            return self.fail("expected an indented line after \":\"");
        }
        self.next();
        Ok(true)
    }

    /// The lines of a block, up to where it ends.
    fn lines(&mut self) -> Vec<Stmt> {
        let mut body = Vec::new();
        while !matches!(self.peek(), Tok::Dedent | Tok::End) {
            let read = self.stmt_into(&mut body);
            self.note(read);
        }
        if self.peek() == &Tok::Dedent {
            self.next();
        }
        body
    }

    fn end_line(&mut self) -> Result<()> {
        match self.peek() {
            Tok::Newline => {
                self.next();
                Ok(())
            }
            Tok::End | Tok::Dedent => Ok(()),
            _ => self.fail("expected the line to end here"),
        }
    }

    /// Read a statement and put it at the end of `body`.
    fn stmt_into(&mut self, body: &mut Vec<Stmt>) -> Result<()> {
        let next = self.tokens.get(self.at + 1).map(|t| &t.tok);
        if let (Tok::Name(word), Some(Tok::Newline)) = (self.peek(), next) {
            if word == "pass" {
                self.next();
                return self.end_line();
            }
        }
        self.before.clear();
        let stmt = self.stmt()?;
        body.append(&mut self.before);
        body.push(stmt);
        Ok(())
    }

    fn stmt(&mut self) -> Result<Stmt> {
        let (line, col) = self.here();
        let made = |kind| Stmt { kind, line, col };
        self.foreign_word()?;
        match self.peek().clone() {
            Tok::Sym("if") => {
                self.next();
                return self.if_rest(line, col);
            }
            Tok::Sym("while") => {
                self.next();
                let cond = self.expr()?;
                let body = self.block()?;
                return Ok(made(StmtKind::While(cond, body)));
            }
            Tok::Sym("for") => {
                self.next();
                let (names, over, body) = self.for_block()?;
                return Ok(made(StmtKind::For(names, over, body)));
            }
            Tok::Sym("try") => {
                self.next();
                return self.try_rest(line, col);
            }
            Tok::Sym("except") => return self.fail("this \"except\" has no \"try\" right above it"),
            Tok::Sym("assert") => {
                self.next();
                let cond = self.expr()?;
                if self.peek() == &Tok::Sym(",") {
                    return self.fail("\"assert\" shows both sides itself, so it takes no message").short("assert takes no message");
                }
                self.end_line()?;
                return Ok(made(StmtKind::Assert(cond)));
            }
            Tok::Sym("import") => return self.fail("\"import\" can't be inside another block"),
            Tok::Name(word) if word == "parallel" => {
                match self.tokens[self.at + 1].tok {
                    Tok::Sym(":") => {
                        self.next();
                        return Ok(made(StmtKind::Parallel(self.block()?)));
                    }
                    Tok::Sym("for") => {
                        self.next();
                        self.next();
                        let (names, over, body) = self.for_block()?;
                        return Ok(made(StmtKind::ParallelFor(names, over, body)));
                    }
                    _ => {}
                }
            }
            Tok::Name(_) if self.is_test() => return self.fail("a test can't be inside another block"),
            Tok::Name(_) if self.starts("group") => return self.fail("a group with a name can't be inside another block"),
            Tok::Sym(word @ ("else" | "elif")) => {
                return self.fail(format!("this \"{word}\" has no \"if\" right above it"));
            }
            Tok::Name(_) if self.starts("tool") => return self.fail("a tool can't be inside another block"),
            Tok::Name(_) if self.starts("agent") => return self.fail("an agent can't be inside another block"),
            Tok::Name(_) if self.is_serve() || self.is_serve_on() => return self.fail("\"serve\" can't be inside another block"),
            Tok::Name(_) if self.is_page() => return self.fail("a page can't be inside another block"),
            Tok::Sym("func") => return self.fail("a func cannot be inside another block"),
            Tok::Indent => return self.fail("this line is indented more than it should be"),
            _ => {}
        }
        let kind = if self.eat("break") {
            StmtKind::Break
        } else if self.eat("continue") {
            StmtKind::Continue
        } else if self.eat("return") {
            let value = if matches!(self.peek(), Tok::Newline | Tok::End | Tok::Dedent) { None } else { Some(self.expr()?) };
            StmtKind::Return(value)
        } else {
            self.assign_or_expr()?
        };
        self.end_line()?;
        Ok(made(kind))
    }

    fn assign_or_expr(&mut self) -> Result<StmtKind> {
        // name is type = value
        if let (Tok::Name(name), Some(Tok::Sym("is"))) = (self.peek().clone(), self.tokens.get(self.at + 1).map(|t| &t.tok)) {
            self.next();
            self.next();
            let ty = self.type_name()?;
            let value = if self.eat("=") { Some(self.expr()?) } else { None };
            return Ok(StmtKind::Declare(name, ty, value));
        }
        let target = self.expr()?;
        let (line, col) = self.here();
        type Join = fn(Box<Expr>, Box<Expr>) -> ExprKind;
        let math: Option<Join> = match self.peek() {
            Tok::Sym("=") => None,
            Tok::Sym("+=") => Some(|a, b| ExprKind::Binary(BinOp::Add, a, b)),
            Tok::Sym("-=") => Some(|a, b| ExprKind::Binary(BinOp::Sub, a, b)),
            Tok::Sym("*=") => Some(|a, b| ExprKind::Binary(BinOp::Mul, a, b)),
            Tok::Sym("/=") => Some(|a, b| ExprKind::Binary(BinOp::Div, a, b)),
            Tok::Sym("//=") => Some(|a, b| ExprKind::Binary(BinOp::FloorDiv, a, b)),
            Tok::Sym("%=") => Some(|a, b| ExprKind::Binary(BinOp::Mod, a, b)),
            Tok::Sym("**=") => Some(ExprKind::Power),
            Tok::Sym("&=") => Some(|a, b| ExprKind::Binary(BinOp::BitAnd, a, b)),
            Tok::Sym("|=") => Some(|a, b| ExprKind::Binary(BinOp::BitOr, a, b)),
            Tok::Sym("^=") => Some(|a, b| ExprKind::Binary(BinOp::BitXor, a, b)),
            Tok::Sym("<<=") => Some(|a, b| ExprKind::Binary(BinOp::Left, a, b)),
            Tok::Sym(">>=") => Some(|a, b| ExprKind::Binary(BinOp::Right, a, b)),
            Tok::Sym(",") => return self.together(target),
            Tok::Sym(":") => {
                let after = self.tokens.get(self.at + 2).map(|t| &t.tok);
                let is_type = matches!(after, Some(Tok::Newline | Tok::Sym("=" | "[")));
                if let (ExprKind::Name(name), Some(Tok::Name(ty)), true) = (&target.kind, self.tokens.get(self.at + 1).map(|t| &t.tok), is_type) {
                    return self.fail(format!("write {name} is {ty}, not {name}: {ty}")).short(format!("{name}: {ty} -> {name} is {ty}"));
                }
                return Ok(StmtKind::Expr(target));
            }
            _ => return Ok(StmtKind::Expr(target)),
        };
        if !can_be_set(&target) {
            return self.fail("only a name, a field or an item can be given a value");
        }
        self.next();
        let mut value = self.expr()?;
        if let Some(join) = math {
            if has_call(&target) {
                return err(line, col, "work out the place on its own line first, then change it");
            }
            value = Expr { kind: join(Box::new(target.clone()), Box::new(value)), line, col };
        }
        if self.peek() == &Tok::Sym("=") {
            return self.fail("give one name a value at a time").short("one = per line");
        }
        Ok(set(target, value))
    }

    /// a, b = b, a or a, b = pair. All values are worked out before any name
    /// gets one.
    fn together(&mut self, first: Expr) -> Result<StmtKind> {
        let (line, col) = self.here();
        let mut targets = vec![first];
        while self.eat(",") {
            if self.peek() != &Tok::Sym("=") {
                targets.push(self.expr()?);
            }
        }
        if self.peek() != &Tok::Sym("=") {
            return err(line, col, "expected the line to end here");
        }
        for target in &targets {
            if !can_be_set(target) {
                return err(target.line, target.col, "only a name, a field or an item can be given a value");
            }
            if has_call(target) {
                return err(target.line, target.col, "work out the place on its own line first, then change it");
            }
        }
        self.next();
        let mut values = vec![self.expr()?];
        while self.eat(",") {
            values.push(self.expr()?);
        }
        let hidden = |i: usize| format!(".{line}.{col}.{i}");
        let named = |i: usize| Expr { kind: ExprKind::Name(hidden(i)), line, col };
        let made = |kind| Stmt { kind, line, col };
        let count = targets.len();
        if values.len() == 1 && count > 1 {
            // The checker knows what ".0/2" is: the first of two.
            self.before.push(made(StmtKind::Assign(hidden(0), values.pop().unwrap())));
            values = (0..count).map(|i| Expr { kind: ExprKind::Field(Box::new(named(0)), format!(".{i}/{count}")), line, col }).collect();
        } else if values.len() != count {
            return err(line, col, format!("there are {count} names here, but {} values", values.len())).short(format!("{count} names, {} values", values.len()));
        } else if !is_in_order(&targets, &values) {
            for (i, value) in values.iter_mut().enumerate() {
                let value = std::mem::replace(value, named(i));
                self.before.push(made(StmtKind::Assign(hidden(i), value)));
            }
        }
        let mut sets: Vec<Stmt> = targets.into_iter().zip(values).map(|(target, value)| made(set(target, value))).collect();
        let last = sets.pop().unwrap();
        self.before.append(&mut sets);
        Ok(last.kind)
    }

    /// The rest of a loop, after "for".
    fn for_block(&mut self) -> Result<(Vec<Named>, Expr, Vec<Stmt>)> {
        let (mut names, groups) = self.for_names()?;
        let (line, col) = self.here();
        self.expect("in")?;
        let over = self.expr()?;
        // Values that are taken apart get their names on the first lines inside.
        let mut inside = Vec::new();
        for (i, group) in groups {
            let hidden = format!(".{line}.{col}.{i}");
            for (at, named) in group.iter().enumerate() {
                let Named { name, line, col } = named.clone();
                let whole = Expr { kind: ExprKind::Name(hidden.clone()), line, col };
                let value = Expr { kind: ExprKind::Field(Box::new(whole), format!(".{at}/{}", group.len())), line, col };
                inside.push(Stmt { kind: StmtKind::Assign(name, value), line, col });
            }
            names.insert(i, Named { name: hidden, line, col });
        }
        inside.append(&mut self.block()?);
        Ok((names, over, inside))
    }

    /// One name for each item, or two: the position and the item, or a dict's
    /// key and value. Names in brackets take a value apart: for i, (x, y) in points.
    /// So do three or more. Those come with their place among the others.
    #[allow(clippy::type_complexity)]
    fn for_names(&mut self) -> Result<(Vec<Named>, Vec<(usize, Vec<Named>)>)> {
        let mut seen: Vec<String> = Vec::new();
        let mut one = |p: &mut Self| {
            let (line, col) = p.here();
            let name = p.name("a name for each item")?;
            if name != "_" && seen.contains(&name) {
                return err(line, col, format!("\"{name}\" is here twice"));
            }
            seen.push(name.clone());
            Ok(Named { name, line, col })
        };
        let (mut names, mut groups, mut count) = (Vec::new(), Vec::new(), 0);
        loop {
            if self.eat("(") {
                let mut group = vec![one(self)?];
                while self.eat(",") {
                    group.push(one(self)?);
                }
                self.expect(")")?;
                groups.push((count, group));
            } else {
                names.push(one(self)?);
            }
            count += 1;
            if !self.eat(",") {
                break;
            }
        }
        if count > 2 {
            if let Some((_, group)) = groups.first() {
                let Named { line, col, .. } = group[0];
                return err(line, col, "a loop has one name, or two: for i, x in items");
            }
            groups.push((0, std::mem::take(&mut names)));
        }
        Ok((names, groups))
    }

    fn try_rest(&mut self, line: usize, col: usize) -> Result<Stmt> {
        let body = self.block()?;
        if !self.eat("except") {
            return self.fail("a \"try\" needs an \"except why:\" below it, saying what to do then").short("try needs except why:");
        }
        let (at, next) = (self.here(), self.tokens.get(self.at + 1).map(|t| t.tok.clone()));
        let why = match (self.peek().clone(), next) {
            (Tok::Name(name), Some(Tok::Sym(":"))) => {
                self.next();
                Some(Named { name, line: at.0, col: at.1 })
            }
            (Tok::Name(_), _) => {
                return self.fail("write \"except why:\"; \"why\" is then the text that says what went wrong").short("except why:");
            }
            _ => None,
        };
        let other = self.block()?;
        if matches!(self.peek(), Tok::Name(word) if word == "finally") {
            return self.fail("there is no \"finally\"; put these lines after the \"try\", where they run either way").short("no finally; put it after");
        }
        if self.peek() == &Tok::Sym("else") {
            return self.fail("a \"try\" has no \"else\"; put these lines at the end of the \"try\"").short("no else after except");
        }
        Ok(Stmt { kind: StmtKind::Try(body, why, other), line, col })
    }

    fn if_rest(&mut self, line: usize, col: usize) -> Result<Stmt> {
        let cond = self.expr()?;
        let then = self.block()?;
        let (next_line, next_col) = self.here();
        let foreign = if self.starts("elseif") || self.starts("elsif") {
            Some(if self.starts("elseif") { "elseif" } else { "elsif" })
        } else if self.peek() == &Tok::Sym("else") && self.tokens[self.at + 1].tok == Tok::Sym("if") {
            Some("else if")
        } else {
            None
        };
        if let Some(word) = foreign {
            return self.fail(format!("write \"elif\" instead of \"{word}\"")).short(format!("{word} -> elif"));
        }
        let other = if self.eat("elif") {
            vec![self.if_rest(next_line, next_col)?]
        } else if self.eat("else") {
            self.block()?
        } else {
            Vec::new()
        };
        Ok(Stmt { kind: StmtKind::If(cond, then, other), line, col })
    }

    /// "->" turns everything to its left into another type, so it binds loosest.
    fn expr(&mut self) -> Result<Expr> {
        let mut value = self.or()?;
        let (line, col) = self.here();
        if self.eat("if") {
            let cond = self.or()?;
            if !self.eat("else") {
                return self.fail("say what it is otherwise, like: a if b else c").short("missing else");
            }
            // One after another: a if b else c if d else e
            let other = self.choice()?;
            value = Expr { kind: ExprKind::Choose(Box::new(cond), Box::new(value), Box::new(other)), line, col };
        }
        let mut converted = None;
        while self.peek() == &Tok::Sym("->") {
            let (line, col) = self.here();
            self.next();
            let to = self.type_name()?;
            value = Expr { kind: ExprKind::Convert(Box::new(value), to.clone()), line, col };
            converted = Some(to);
        }
        if let (Some(to), Tok::Sym(op)) = (converted, self.peek()) {
            if !matches!(*op, ":" | ")" | "," | "]" | "}" | "=" | "+=" | "-=" | "*=" | "/=" | "//=" | "%=" | "**=" | "&=" | "|=" | "^=" | "<<=" | ">>=" | "for" | "if" | "else") {
                let msg = format!("put brackets around the conversion, like (x -> {}) {op} 1", to.name());
                return self.fail(msg);
            }
        }
        Ok(value)
    }

    /// The part after "else", which can be another choice.
    fn choice(&mut self) -> Result<Expr> {
        let value = self.or()?;
        let (line, col) = self.here();
        if !self.eat("if") {
            return Ok(value);
        }
        let cond = self.or()?;
        if !self.eat("else") {
            return self.fail("say what it is otherwise, like: a if b else c").short("missing else");
        }
        let other = self.choice()?;
        Ok(Expr { kind: ExprKind::Choose(Box::new(cond), Box::new(value), Box::new(other)), line, col })
    }

    fn or(&mut self) -> Result<Expr> {
        let mut left = self.and()?;
        loop {
            let (line, col) = self.here();
            if !self.eat("or") {
                return Ok(left);
            }
            let right = self.and()?;
            left = Expr { kind: ExprKind::Or(Box::new(left), Box::new(right)), line, col };
        }
    }

    fn and(&mut self) -> Result<Expr> {
        let mut left = self.not()?;
        loop {
            let (line, col) = self.here();
            if !self.eat("and") {
                return Ok(left);
            }
            let right = self.not()?;
            left = Expr { kind: ExprKind::And(Box::new(left), Box::new(right)), line, col };
        }
    }

    fn not(&mut self) -> Result<Expr> {
        let (line, col) = self.here();
        if self.eat("not") {
            let inner = self.not()?;
            return Ok(Expr { kind: ExprKind::Not(Box::new(inner)), line, col });
        }
        self.comparison()
    }

    fn comparison_op(&self) -> Option<BinOp> {
        match self.peek() {
            Tok::Sym("==") => Some(BinOp::Eq),
            Tok::Sym("!=") => Some(BinOp::Ne),
            Tok::Sym("<") => Some(BinOp::Lt),
            Tok::Sym("<=") => Some(BinOp::Le),
            Tok::Sym(">") => Some(BinOp::Gt),
            Tok::Sym(">=") => Some(BinOp::Ge),
            _ => None,
        }
    }

    fn comparison(&mut self) -> Result<Expr> {
        let left = self.bits(0)?;
        if self.peek() == &Tok::Sym("is") {
            return self.fail("to compare two values, use \"==\"").short("is -> ==");
        }
        let (line, col) = self.here();
        let negated = self.peek() == &Tok::Sym("not") && self.tokens[self.at + 1].tok == Tok::Sym("in");
        if negated {
            self.next();
        }
        if self.eat("in") {
            let container = self.bits(0)?;
            let found = Expr { kind: ExprKind::In(Box::new(left), Box::new(container)), line, col };
            return Ok(if negated { Expr { kind: ExprKind::Not(Box::new(found)), line, col } } else { found });
        }
        let mut left = left;
        let mut all: Option<Expr> = None;
        while let Some(op) = self.comparison_op() {
            let (line, col) = self.here();
            self.next();
            let right = self.bits(0)?;
            // 0 < x < 10 is 0 < x and x < 10.
            if self.comparison_op().is_some() && has_call(&right) {
                return self.fail("compare two things at a time, joined with \"and\"");
            }
            let one = Expr { kind: ExprKind::Binary(op, Box::new(left), Box::new(right.clone())), line, col };
            all = Some(match all {
                Some(before) => Expr { kind: ExprKind::And(Box::new(before), Box::new(one)), line, col },
                None => one,
            });
            left = right;
        }
        Ok(all.unwrap_or(left))
    }

    /// a | b, a ^ b, a & b, and a << b with a >> b, from loose to tight.
    fn bits(&mut self, level: usize) -> Result<Expr> {
        const LEVELS: [&[(&str, BinOp)]; 4] = [
            &[("|", BinOp::BitOr)],
            &[("^", BinOp::BitXor)],
            &[("&", BinOp::BitAnd)],
            &[("<<", BinOp::Left), (">>", BinOp::Right)],
        ];
        let Some(signs) = LEVELS.get(level) else { return self.sum() };
        let mut left = self.bits(level + 1)?;
        loop {
            let (line, col) = self.here();
            let Some((_, op)) = signs.iter().find(|(sign, _)| self.peek() == &Tok::Sym(sign)) else { return Ok(left) };
            self.next();
            let right = self.bits(level + 1)?;
            left = Expr { kind: ExprKind::Binary(*op, Box::new(left), Box::new(right)), line, col };
        }
    }

    fn sum(&mut self) -> Result<Expr> {
        let mut left = self.term()?;
        loop {
            let (line, col) = self.here();
            let op = if self.eat("+") {
                BinOp::Add
            } else if self.eat("-") {
                BinOp::Sub
            } else {
                return Ok(left);
            };
            let right = self.term()?;
            left = Expr { kind: ExprKind::Binary(op, Box::new(left), Box::new(right)), line, col };
        }
    }

    fn term(&mut self) -> Result<Expr> {
        let mut left = self.unary()?;
        loop {
            let (line, col) = self.here();
            let op = if self.eat("*") {
                BinOp::Mul
            } else if self.eat("/") {
                BinOp::Div
            } else if self.eat("//") {
                BinOp::FloorDiv
            } else if self.eat("%") {
                BinOp::Mod
            } else {
                return Ok(left);
            };
            let right = self.unary()?;
            left = Expr { kind: ExprKind::Binary(op, Box::new(left), Box::new(right)), line, col };
        }
    }

    fn unary(&mut self) -> Result<Expr> {
        let (line, col) = self.here();
        if self.eat("-") {
            let inner = self.unary()?;
            return Ok(Expr { kind: ExprKind::Neg(Box::new(inner)), line, col });
        }
        if self.eat("~") {
            let inner = Box::new(self.unary()?);
            let ones = Box::new(Expr { kind: ExprKind::Int(-1), line, col });
            return Ok(Expr { kind: ExprKind::Binary(BinOp::BitXor, inner, ones), line, col });
        }
        let base = self.postfix()?;
        let (line, col) = self.here();
        if !self.eat("**") {
            return Ok(base);
        }
        // From the right: 2 ** 3 ** 2 is 2 ** 9.
        let power = self.unary()?;
        Ok(Expr { kind: ExprKind::Power(Box::new(base), Box::new(power)), line, col })
    }

    /// A value followed by any number of .field, .method(...) and [position].
    fn postfix(&mut self) -> Result<Expr> {
        let mut value = self.atom()?;
        loop {
            if self.eat(".") {
                let (line, col) = self.here();
                let name = self.name("a name after \".\"")?;
                let kind = if self.eat("(") {
                    let (args, by) = self.args()?;
                    if by.is_some() {
                        return err(line, col, "\"by=\" only works in max, min and sort");
                    }
                    ExprKind::Method(Box::new(value), name, args)
                } else {
                    ExprKind::Field(Box::new(value), name)
                };
                value = Expr { kind, line, col };
            } else if self.peek() == &Tok::Sym("[") {
                let (line, col) = self.here();
                self.next();
                let from = if self.peek() == &Tok::Sym(":") { None } else { Some(Box::new(self.expr()?)) };
                let kind = if self.eat(":") {
                    let to = if matches!(self.peek(), Tok::Sym("]" | ":")) { None } else { Some(Box::new(self.expr()?)) };
                    let backwards = [":", "-"].map(Tok::Sym).into_iter().chain([Tok::Int(1), Tok::Sym("]")]);
                    if from.is_none() && to.is_none() && self.tokens[self.at..].iter().map(|t| &t.tok).take(4).eq(&backwards.collect::<Vec<_>>()) {
                        // xs[::-1]
                        self.at += 3;
                        ExprKind::Call("reverse".into(), vec![value], None)
                    } else if self.peek() == &Tok::Sym(":") {
                        return self.fail("a part has a start and an end, like [1:3], and no step").short("no step in [a:b]");
                    } else {
                        ExprKind::Part(Box::new(value), from, to)
                    }
                } else {
                    ExprKind::Index(Box::new(value), from.unwrap())
                };
                self.expect("]")?;
                value = Expr { kind, line, col };
            } else {
                return Ok(value);
            }
        }
    }

    /// The values of a group without a name, after its "(".
    fn group(&mut self) -> Result<Vec<(String, Expr)>> {
        let mut values: Vec<(String, Expr)> = Vec::new();
        while !self.eat(")") {
            let (line, col) = self.here();
            let name = self.name("a name for the value")?;
            if values.iter().any(|(n, _)| *n == name) {
                return err(line, col, format!("this group has two values called \"{name}\""));
            }
            if !self.eat("=") {
                return self.fail(format!("give \"{name}\" a value, like {name} = 1"));
            }
            values.push((name, self.expr()?));
            if !self.eat(",") {
                self.expect(")")?;
                break;
            }
        }
        Ok(values)
    }

    /// The inputs of a call, after its "(". Also reads by=.field.
    fn args(&mut self) -> Result<(Vec<Expr>, Option<String>)> {
        let mut args = Vec::new();
        let mut by = None;
        while !self.eat(")") {
            let next = self.tokens.get(self.at + 1).map(|t| &t.tok);
            if let (Tok::Name(name), Some(Tok::Sym("="))) = (self.peek().clone(), next) {
                let (line, col) = self.here();
                self.next();
                self.next();
                if name == "by" && self.eat(".") {
                    by = Some(self.name("a field name")?);
                } else {
                    let twice = |a: &Expr| matches!(&a.kind, ExprKind::Given(n, _) if *n == name);
                    if args.iter().any(twice) {
                        return err(line, col, format!("\"{name}\" is given twice"));
                    }
                    let value = self.expr()?;
                    args.push(Expr { kind: ExprKind::Given(name, Box::new(value)), line, col });
                }
            } else {
                if args.last().is_some_and(|a| matches!(a.kind, ExprKind::Given(..))) {
                    return self.fail("inputs without a name come before those with one").short("unnamed inputs first");
                }
                args.push(self.expr()?);
            }
            if !self.eat(",") {
                self.expect(")")?;
                break;
            }
        }
        Ok((args, by))
    }

    fn atom(&mut self) -> Result<Expr> {
        let (line, col) = self.here();
        let made = |kind| Ok(Expr { kind, line, col });
        match self.peek().clone() {
            Tok::Int(n) => {
                self.next();
                made(ExprKind::Int(n))
            }
            Tok::Float(n) => {
                self.next();
                made(ExprKind::Float(n))
            }
            Tok::Str(text) => {
                self.next();
                self.one_text()?;
                made(ExprKind::Str(text))
            }
            Tok::Sym("True") => {
                self.next();
                made(ExprKind::Bool(true))
            }
            Tok::Sym("False") => {
                self.next();
                made(ExprKind::Bool(false))
            }
            Tok::Sym("(") => {
                self.next();
                let next = self.tokens.get(self.at + 1).map(|t| &t.tok);
                if matches!((self.peek(), next), (Tok::Name(_), Some(Tok::Sym("=")))) {
                    return made(ExprKind::Group(self.group()?));
                }
                let inner = self.expr()?;
                if self.peek() == &Tok::Sym(",") {
                    return err(line, col, "give each value a name, like (x = 1, y = 2)");
                }
                self.expect(")")?;
                Ok(inner)
            }
            Tok::Sym("[") => {
                self.next();
                let mut items = Vec::new();
                while !self.eat("]") {
                    let item = self.expr()?;
                    if items.is_empty() && self.peek() == &Tok::Sym("for") {
                        return made(self.each(None, item, "]")?);
                    }
                    items.push(item);
                    if !self.eat(",") {
                        self.expect("]")?;
                        break;
                    }
                }
                made(ExprKind::List(items))
            }
            Tok::Sym("{") => {
                self.next();
                let mut items = Vec::new();
                while !self.eat("}") {
                    let key = self.expr()?;
                    if !self.eat(":") {
                        return self.fail("a dict has a key and a value for each thing, like {\"a\": 1}").short("expected key: value");
                    }
                    let value = self.expr()?;
                    if items.is_empty() && self.peek() == &Tok::Sym("for") {
                        return made(self.each(Some(key), value, "}")?);
                    }
                    items.push((key, value));
                    if !self.eat(",") {
                        self.expect("}")?;
                        break;
                    }
                }
                made(ExprKind::Dict(items))
            }
            tok @ (Tok::Mixed(_) | Tok::Html(_)) => {
                self.next();
                let (pieces, is_html) = match tok {
                    Tok::Html(pieces) => (pieces, true),
                    Tok::Mixed(pieces) => (pieces, false),
                    _ => unreachable!("looked at above"),
                };
                let mut parts = Vec::new();
                for piece in pieces {
                    match piece {
                        Piece::Text(text) if text.is_empty() => {}
                        Piece::Text(text) => parts.push((Expr { kind: ExprKind::Str(text), line, col }, Look::default())),
                        Piece::Code(tokens, look) => {
                            let end = tokens.last().map_or(col, |t| t.col);
                            let look = look.map_or(Ok(Look::default()), |look| read_look(&look, line, end + 1))?;
                            let mut inner = Parser { tokens, at: 0, named_types: Vec::new(), before: Vec::new(), errors: Vec::new() };
                            let value = inner.expr()?;
                            if inner.peek() != &Tok::End {
                                return inner.fail("expected \"}\" here");
                            }
                            self.named_types.append(&mut inner.named_types);
                            // A text in braces is a value, not a part of the page.
                            let is_text = is_html && matches!(value.kind, ExprKind::Str(_));
                            let value = if is_text { Expr { line, col, kind: ExprKind::Mixed(vec![(value, Look::default())]) } } else { value };
                            parts.push((value, look));
                        }
                    }
                }
                self.one_text()?;
                made(if is_html { ExprKind::Html(parts) } else { ExprKind::Mixed(parts) })
            }
            Tok::Name(name) if name == "lambda" && !matches!(self.tokens[self.at + 1].tok, Tok::Sym("=" | ")" | ",") | Tok::Newline) => {
                self.fail("there is no \"lambda\"; write a func").short("no lambda; use func")
            }
            Tok::Name(name) => {
                self.next();
                if !self.eat("(") {
                    return made(ExprKind::Name(name));
                }
                let (args, by) = self.args()?;
                made(ExprKind::Call(name, args, by))
            }
            _ => self.fail("expected a value here").short("expected a value"),
        }
    }
}

impl Parser {
    /// Two texts next to each other are most often a forgotten comma.
    fn one_text(&self) -> Result<()> {
        if matches!(self.peek(), Tok::Str(_) | Tok::Mixed(_) | Tok::Html(_)) {
            return self.fail("there are two texts in a row; put \",\" or \"+\" between them").short("two texts; add , or +");
        }
        Ok(())
    }

    /// The rest of [item for x in items if cond], after the item.
    fn each(&mut self, key: Option<Expr>, item: Expr, end: &'static str) -> Result<ExprKind> {
        self.expect("for")?;
        let (line, col) = self.here();
        let (names, groups) = self.for_names()?;
        if !groups.is_empty() {
            return err(line, col, "this form has one name, or two; use a loop to take values apart").short("one or two names; else use a loop");
        }
        self.expect("in")?;
        // The "if" after it is not part of the values.
        let over = self.or()?;
        let only = if self.eat("if") { Some(self.or()?) } else { None };
        if matches!(self.peek(), Tok::Sym("for" | "if")) {
            return self.fail("this form has one \"for\" and at most one \"if\"; use a loop for more").short("one for, one if; else use a loop");
        }
        self.expect(end)?;
        Ok(ExprKind::Each(Box::new(Each { key, item, names, over, only })))
    }
}

/// What follows ":" in f"{price:>8.2f}".
fn read_look(text: &str, line: usize, col: usize) -> Result<Look> {
    let mut look = Look::default();
    let mut rest = text;
    let eat = |what: &str, rest: &mut &str| {
        let found = rest.starts_with(what);
        *rest = &rest[if found { what.len() } else { 0 }..];
        found
    };
    let number = |rest: &mut &str| {
        let end = rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len());
        let (digits, after) = rest.split_at(end);
        *rest = after;
        digits.parse::<usize>().ok()
    };
    look.side = ['<', '>', '^'].into_iter().find(|side| eat(&side.to_string(), &mut rest));
    look.zeros = eat("0", &mut rest);
    look.width = number(&mut rest).unwrap_or(0);
    look.commas = eat(",", &mut rest);
    if eat(".", &mut rest) {
        look.decimals = number(&mut rest);
        look.percent = eat("%", &mut rest);
        let ended = look.percent || eat("f", &mut rest);
        if look.decimals.is_none() || !ended {
            return err(line, col, "write how many digits follow the point like .2f").short(".2 -> .2f");
        }
    } else if eat("%", &mut rest) {
        return err(line, col, "say how many digits follow the point, like .1%").short("% -> .1%");
    } else if !eat("d", &mut rest) && eat("f", &mut rest) {
        return err(line, col, "say how many digits follow the point, like .2f").short("f -> .2f");
    }
    let odd = look.zeros && (look.commas || look.side.is_some()) || look.width > 999 || look.decimals.is_some_and(|d| d > 99);
    if !rest.is_empty() || odd || look == Look::default() {
        let msg = format!("\"{text}\" is not a way to show a value; use one like .2f, 05, >10, <10, ^10 or a comma");
        return err(line, col, msg).short(format!("{text}: use .2f 05 >10 <10 ^10 ,"));
    }
    Ok(look)
}

/// Written out in full, so that it is the same wherever it is used.
fn is_plain(expr: &Expr) -> bool {
    match &expr.kind {
        // The checker makes sure that this is a fixed value like LIMIT = 10.
        ExprKind::Name(_) => true,
        ExprKind::Field(file, _) => matches!(file.kind, ExprKind::Name(_)),
        ExprKind::Int(_) | ExprKind::Float(_) | ExprKind::Bool(_) | ExprKind::Str(_) => true,
        ExprKind::Neg(a) => matches!(a.kind, ExprKind::Int(_) | ExprKind::Float(_)),
        ExprKind::List(items) => items.iter().all(is_plain),
        ExprKind::Dict(items) => items.iter().all(|(k, v)| is_plain(k) && is_plain(v)),
        ExprKind::Group(items) => items.iter().all(|(_, value)| is_plain(value)),
        // City("Leh", 4), also from another file. The checker turns down any other call.
        ExprKind::Call(_, args, None) => args.iter().all(is_plain),
        ExprKind::Method(file, _, args) => matches!(file.kind, ExprKind::Name(_)) && args.iter().all(is_plain),
        ExprKind::Given(_, value) => is_plain(value),
        _ => false,
    }
}

fn has_call(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::Call(..) | ExprKind::Method(..) | ExprKind::Each(_) => true,
        ExprKind::Field(a, _) | ExprKind::Neg(a) | ExprKind::Not(a) | ExprKind::Convert(a, _) | ExprKind::Given(_, a) => has_call(a),
        ExprKind::Index(a, b) | ExprKind::Binary(_, a, b) | ExprKind::And(a, b) | ExprKind::Or(a, b) | ExprKind::In(a, b) | ExprKind::Power(a, b) => {
            has_call(a) || has_call(b)
        }
        ExprKind::Choose(a, b, c) => has_call(a) || has_call(b) || has_call(c),
        ExprKind::Part(a, from, to) => has_call(a) || [from, to].into_iter().flatten().any(|e| has_call(e)),
        ExprKind::Mixed(parts) | ExprKind::Html(parts) => parts.iter().any(|(value, _)| has_call(value)),
        ExprKind::Dict(items) => items.iter().any(|(k, v)| has_call(k) || has_call(v)),
        ExprKind::List(items) => items.iter().any(has_call),
        ExprKind::Group(items) => items.iter().any(|(_, value)| has_call(value)),
        _ => false,
    }
}

fn can_be_set(expr: &Expr) -> bool {
    matches!(expr.kind, ExprKind::Name(_) | ExprKind::Field(..) | ExprKind::Index(..))
}

fn set(target: Expr, value: Expr) -> StmtKind {
    match target.kind {
        ExprKind::Name(name) => StmtKind::Assign(name, value),
        _ => StmtKind::Set(target, value),
    }
}

/// Whether giving each name its value one after the other does the same as
/// working out all values first. A value that can fail has to come before any
/// name is changed, because an "except" can still read them.
fn is_in_order(targets: &[Expr], values: &[Expr]) -> bool {
    fn reads(expr: &Expr, targets: &[Expr]) -> bool {
        let is_target = |name: &String| targets.iter().any(|t| matches!(&t.kind, ExprKind::Name(target) if target == name));
        matches!(&expr.kind, ExprKind::Name(name) if is_target(name)) || expr.parts().into_iter().any(|part| reads(part, targets))
    }
    let only_names = targets.iter().all(|t| matches!(t.kind, ExprKind::Name(_)));
    only_names && values.iter().enumerate().skip(1).all(|(i, value)| is_plain(value) && !reads(value, &targets[..i]))
}
