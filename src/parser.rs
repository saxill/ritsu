use crate::ast::*;
use crate::error::{Error, Result, Short, err};
use crate::lexer::{Tok, Token};

/// Read the whole program. A line that can't be read is noted and skipped, so
/// that all such lines are reported at once.
pub fn parse(tokens: Vec<Token>) -> std::result::Result<Program, Vec<Error>> {
    let mut p = Parser { tokens, at: 0, named_types: Vec::new(), errors: Vec::new() };
    let mut program = Program { records: Vec::new(), named_types: Vec::new(), funcs: Vec::new(), agents: Vec::new(), main: Vec::new() };
    while p.peek() != &Tok::End {
        if p.peek() == &Tok::Dedent {
            // Left over from a block that was skipped.
            p.next();
            continue;
        }
        let read = if p.peek() == &Tok::Sym("func") || p.starts("tool") {
            p.func().map(|f| program.funcs.push(f))
        } else if p.starts("group") {
            p.record().map(|r| program.records.push(r))
        } else if p.starts("agent") {
            p.agent().map(|a| program.agents.push(a))
        } else if p.is_serve() {
            p.serve().map(|s| program.main.push(s))
        } else {
            p.stmt().map(|s| program.main.push(s))
        };
        p.note(read);
    }
    program.named_types = p.named_types;
    if p.errors.is_empty() { Ok(program) } else { Err(p.errors) }
}

struct Parser {
    tokens: Vec<Token>,
    at: usize,
    named_types: Vec<(String, usize, usize)>,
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

    /// Keep a mistake and move on to the next line that can be read.
    fn note(&mut self, read: Result<()>) {
        let Err(error) = read else { return };
        self.errors.push(error);
        self.skip_line();
        // The rest of an "if" that could not be read goes with it.
        while matches!(self.peek(), Tok::Sym("else" | "elif")) {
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
            let fields = self.params()?;
            if fields.is_empty() {
                return err(line, col, "a group needs at least one value");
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
            other => {
                self.named_types.push((other.to_string(), line, col));
                Ok(Type::Record(other.to_string()))
            }
        }
    }

    /// Starts with "func" or "tool".
    fn func(&mut self) -> Result<Func> {
        let (line, col) = self.here();
        let is_tool = self.next() != Tok::Sym("func");
        let name = self.name("a function name")?;
        let params = self.params()?;
        let returns = if self.eat("->") { Some(self.type_name()?) } else { None };
        self.open_block()?;
        let about = self.about();
        let body = self.lines();
        Ok(Func { name, is_tool, about, params, returns, body, line, col })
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
        self.open_block()?;
        let mut agent = Agent { name, about: self.about(), model: String::new(), tools: Vec::new(), line, col };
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
        let word = self.name("\"model\" or \"tools\"")?;
        if !matches!(word.as_str(), "model" | "tools") {
            return err(line, col, format!("an agent has \"model\" and \"tools\", not \"{word}\""))
                .short(format!("agent has model, tools; no {word}"));
        }
        if seen.contains(&word) {
            return err(line, col, format!("this agent already has \"{word}\"")).short(format!("{word} twice"));
        }
        if !self.eat(":") {
            return self.fail(format!("write \":\" after \"{word}\"")).short(format!("missing : after {word}"));
        }
        if word == "tools" {
            agent.tools = self.tool_names()?;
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
            ("import" | "from", Some(Tok::Name(_))) => self.fail("there are no imports in Ritsu").short("no imports"),
            ("let" | "var" | "const", Some(Tok::Name(name))) => {
                self.fail(format!("leave out \"{word}\"; write {name} = ...")).short(format!("drop {word}"))
            }
            ("serve", Some(Tok::Name(name))) => {
                self.fail(format!("write the tools in square brackets, like: serve [{name}]")).short(format!("serve [{name}]"))
            }
            ("print", Some(Tok::Str(_) | Tok::Int(_) | Tok::Float(_) | Tok::Name(_))) => {
                self.fail("put brackets around it, like print(\"a\")").short("print needs brackets")
            }
            ("pass", Some(Tok::Newline)) => {
                self.fail("there is no \"pass\"; a block needs a line that does something").short("no pass")
            }
            ("try", Some(Tok::Sym(":"))) | ("raise" | "throw", Some(_)) if next != Some(&Tok::Sym("=")) => {
                self.fail("errors can't be caught yet").short("no try/raise")
            }
            _ => Ok(()),
        }
    }

    /// group City(name is str, temp is int)
    fn record(&mut self) -> Result<Record> {
        let (line, col) = self.here();
        self.next();
        let name = self.name("a name for the type")?;
        let fields = self.params()?;
        self.end_line()?;
        Ok(Record { name, fields, line, col })
    }

    /// (name is type, name is type)
    fn params(&mut self) -> Result<Vec<(String, Type)>> {
        self.expect("(")?;
        let mut params = Vec::new();
        while !self.eat(")") {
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
            params.push((param, self.type_name()?));
            if !self.eat(",") {
                self.expect(")")?;
                break;
            }
        }
        Ok(params)
    }

    /// A ":" followed by indented lines.
    fn block(&mut self) -> Result<Vec<Stmt>> {
        self.open_block()?;
        Ok(self.lines())
    }

    /// The ":" and the step to the right after it.
    fn open_block(&mut self) -> Result<()> {
        match self.peek() {
            Tok::Newline => return self.fail("this line needs \":\" at the end").short("missing :"),
            Tok::Sym("=") => return self.fail("use \"==\" to compare").short("= -> =="),
            _ => self.expect(":")?,
        }
        if self.peek() != &Tok::Newline {
            return self.fail("start a new line after \":\"");
        }
        self.next();
        if self.peek() != &Tok::Indent {
            return self.fail("expected an indented line after \":\"");
        }
        self.next();
        Ok(())
    }

    /// The lines of a block, up to where it ends.
    fn lines(&mut self) -> Vec<Stmt> {
        let mut body = Vec::new();
        while !matches!(self.peek(), Tok::Dedent | Tok::End) {
            let read = self.stmt().map(|s| body.push(s));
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
                let name = self.name("a name for each item")?;
                self.expect("in")?;
                let over = self.expr()?;
                let body = self.block()?;
                return Ok(made(StmtKind::For(name, over, body)));
            }
            Tok::Name(_) if self.starts("group") => return self.fail("a group with a name can't be inside another block"),
            Tok::Sym(word @ ("else" | "elif")) => {
                return self.fail(format!("this \"{word}\" has no \"if\" right above it"));
            }
            Tok::Name(_) if self.starts("tool") => return self.fail("a tool can't be inside another block"),
            Tok::Name(_) if self.starts("agent") => return self.fail("an agent can't be inside another block"),
            Tok::Name(_) if self.is_serve() => return self.fail("\"serve\" can't be inside another block"),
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
        let math = match self.peek() {
            Tok::Sym("=") => None,
            Tok::Sym("+=") => Some(BinOp::Add),
            Tok::Sym("-=") => Some(BinOp::Sub),
            Tok::Sym("*=") => Some(BinOp::Mul),
            _ => return Ok(StmtKind::Expr(target)),
        };
        if !matches!(target.kind, ExprKind::Name(_) | ExprKind::Field(..) | ExprKind::Index(..)) {
            return self.fail("only a name, a field or an item can be given a value");
        }
        self.next();
        let mut value = self.expr()?;
        if let Some(math) = math {
            if has_call(&target) {
                return err(line, col, "work out the place on its own line first, then change it");
            }
            value = Expr { kind: ExprKind::Binary(math, Box::new(target.clone()), Box::new(value)), line, col };
        }
        Ok(match target.kind {
            ExprKind::Name(name) => StmtKind::Assign(name, value),
            _ => StmtKind::Set(target, value),
        })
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
        let mut converted = None;
        while self.peek() == &Tok::Sym("->") {
            let (line, col) = self.here();
            self.next();
            let to = self.type_name()?;
            value = Expr { kind: ExprKind::Convert(Box::new(value), to.clone()), line, col };
            converted = Some(to);
        }
        if let (Some(to), Tok::Sym(op)) = (converted, self.peek()) {
            if !matches!(*op, ":" | ")" | "," | "]" | "=" | "+=" | "-=" | "*=") {
                let msg = format!("put brackets around the conversion, like (x -> {}) {op} 1", to.name());
                return self.fail(msg);
            }
        }
        Ok(value)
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
        let left = self.sum()?;
        if self.peek() == &Tok::Sym("is") {
            return self.fail("to compare two values, use \"==\"").short("is -> ==");
        }
        let (line, col) = self.here();
        let negated = self.peek() == &Tok::Sym("not") && self.tokens[self.at + 1].tok == Tok::Sym("in");
        if negated {
            self.next();
        }
        if self.eat("in") {
            let container = self.sum()?;
            let found = Expr { kind: ExprKind::In(Box::new(left), Box::new(container)), line, col };
            return Ok(if negated { Expr { kind: ExprKind::Not(Box::new(found)), line, col } } else { found });
        }
        let Some(op) = self.comparison_op() else { return Ok(left) };
        let (line, col) = self.here();
        self.next();
        let right = self.sum()?;
        if self.comparison_op().is_some() {
            return self.fail("compare two things at a time, joined with \"and\"");
        }
        Ok(Expr { kind: ExprKind::Binary(op, Box::new(left), Box::new(right)), line, col })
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
        self.postfix()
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
                let part = |p: &Parser| p.peek() == &Tok::Sym(":");
                if part(self) {
                    return err(line, col, "taking a part like [1:3] is not supported yet");
                }
                let index = self.expr()?;
                if part(self) {
                    return err(line, col, "taking a part like [1:3] is not supported yet");
                }
                self.expect("]")?;
                value = Expr { kind: ExprKind::Index(Box::new(value), Box::new(index)), line, col };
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
                if name != "by" {
                    return self.fail("inputs are given in order, without names");
                }
                self.next();
                self.next();
                if !self.eat(".") {
                    return self.fail("write the field with a dot, like by=.temp");
                }
                by = Some(self.name("a field name")?);
            } else {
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
                    items.push(self.expr()?);
                    if !self.eat(",") {
                        self.expect("]")?;
                        break;
                    }
                }
                made(ExprKind::List(items))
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

fn has_call(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::Call(..) | ExprKind::Method(..) => true,
        ExprKind::Field(a, _) | ExprKind::Neg(a) | ExprKind::Not(a) | ExprKind::Convert(a, _) => has_call(a),
        ExprKind::Index(a, b) | ExprKind::Binary(_, a, b) | ExprKind::And(a, b) | ExprKind::Or(a, b) | ExprKind::In(a, b) => {
            has_call(a) || has_call(b)
        }
        ExprKind::List(items) => items.iter().any(has_call),
        ExprKind::Group(items) => items.iter().any(|(_, value)| has_call(value)),
        _ => false,
    }
}
