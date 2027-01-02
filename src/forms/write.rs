//! Writes a program, from what the reader found, in either syntax.

use super::read::type_of;
use super::words::{self, Word};
use super::{Agent, Block, Do, Form, Func, Given, Input, Line, NOT_WORDS, Names, Node, Otherwise, PAGES, Part, Place, STARTS, Type, What, is_sentence};

pub fn program(lines: &[Line], form: Form) -> String {
    let mut writer = Writer::new(form);
    writer.lines(lines, 0, false);
    writer.out
}

/// In the human syntax, with the place in the source of what was written.
pub fn with_places(lines: &[Line]) -> (String, Vec<(Place, Place)>) {
    let mut writer = Writer::new(Form::Human);
    writer.lines(lines, 0, false);
    (writer.out, writer.places)
}

// How tightly a value holds together, loosest first.
const ANY: u8 = 0;
const CHOICE: u8 = 1;
const OR: u8 = 2;
const NOT: u8 = 4;
const COMPARE: u8 = 5;
/// The loosest of the arithmetic signs.
const BITS: u8 = 6;
const SIGN: u8 = 12;
const POSTFIX: u8 = 14;

fn tightness(node: &Node) -> u8 {
    match &node.what {
        What::Convert(..) => ANY,
        What::Choose(_) => CHOICE,
        What::Binary(sign, ..) => match *sign {
            "or" => OR,
            "and" => OR + 1,
            "|" => BITS,
            "^" => BITS + 1,
            "&" => BITS + 2,
            "<<" | ">>" => BITS + 3,
            "+" | "-" => BITS + 4,
            _ => BITS + 5,
        },
        What::Not(_) => NOT,
        What::Compare(..) => COMPARE,
        What::Sign(..) => SIGN,
        What::Power(..) => SIGN + 1,
        _ => POSTFIX,
    }
}

/// Whether there is no space in this, other than between brackets and quotes.
fn is_tight(code: &str) -> bool {
    let Ok(tokens) = words::all(code, Form::Agent) else { return false };
    let mut depth = 0;
    let line = tokens.iter().take_while(|t| !matches!(t.word, Word::NewLine | Word::End));
    line.enumerate().all(|(i, token)| {
        let fits = i == 0 || depth > 0 || !token.spaced;
        match token.word {
            Word::Sign("(" | "[" | "{") => depth += 1,
            Word::Sign(")" | "]" | "}") => depth -= 1,
            _ => {}
        }
        fits
    })
}

/// The name that something like a.b[0].c starts with.
fn root(node: &Node) -> Option<&str> {
    match &node.what {
        What::Name(name) => Some(name),
        What::Field(of, _) | What::Index(of, _) | What::Call(of, _) => root(of),
        _ => None,
    }
}

fn is_text(line: &Line) -> bool {
    matches!(&line.what, Do::Value(Node { what: What::Text(_), .. }))
}

/// Whether this can stand behind ":" on the line above its block.
fn is_short(line: &Line) -> bool {
    let what = matches!(
        line.what,
        Do::Word(_) | Do::Return(_) | Do::Assert(_) | Do::Let(..) | Do::Set(..) | Do::SetMany(..) | Do::Value(_)
    );
    what && !line.gap && line.note.is_none()
}

/// The end of range(n), for "for i<n".
fn up_to(over: &Node) -> Option<&Node> {
    let What::Call(called, given) = &over.what else { return None };
    match (&called.what, given.as_slice()) {
        (What::Name(name), [Given::Value(end)]) if name == "range" => Some(end),
        _ => None,
    }
}

/// A letter that would not be seen.
fn is_unseen(c: char) -> bool {
    c.is_control() || matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{feff}')
}

/// Whether a text reads better, and stays itself, between """ on lines.
fn is_long_text(parts: &[Part]) -> bool {
    let shape: String = parts.iter().map(|p| if let Part::Text(text) = p { text.as_str() } else { "{}" }).collect();
    let lines: Vec<&str> = shape.split('\n').collect();
    let indent = |line: &str| line.len() - line.trim_start_matches(' ').len();
    let is_blank = |line: &&str| !line.is_empty() && indent(line) == line.len();
    let counted = lines.iter().enumerate().filter(|(i, line)| !line.is_empty() || *i == lines.len() - 1);
    lines.len() > 2 && !lines.iter().any(is_blank) && counted.map(|(_, line)| indent(line)).min() == Some(0)
}

/// An if with the same value compared on each branch.
struct Cases<'a> {
    one: &'a Node,
    each: Vec<(&'a Node, Place, &'a Block)>,
    other: Option<&'a Block>,
}

struct Writer {
    form: Form,
    out: String,
    /// Where the next letter goes.
    at: Place,
    places: Vec<(Place, Place)>,
    /// How far in the line being written is.
    depth: usize,
    in_braces: bool,
}

impl Writer {
    fn new(form: Form) -> Writer {
        Writer { form, out: String::new(), at: (1, 1), places: Vec::new(), depth: 0, in_braces: false }
    }

    fn is_agent(&self) -> bool {
        self.form == Form::Agent
    }

    /// The first of these for the human syntax, the second for the agent one.
    fn pick(&self, human: &'static str, agent: &'static str) -> &'static str {
        if self.is_agent() { agent } else { human }
    }

    fn put(&mut self, text: &str) {
        for c in text.chars() {
            self.at = if c == '\n' { (self.at.0 + 1, 1) } else { (self.at.0, self.at.1 + 1) };
        }
        self.out += text;
    }

    fn mark(&mut self, place: Place) {
        self.places.push((self.at, place));
    }

    /// What "write" would put here, without putting it.
    fn sketch(&self, write: impl FnOnce(&mut Writer)) -> String {
        let mut writer = Writer::new(self.form);
        writer.in_braces = self.in_braces;
        write(&mut writer);
        writer.out
    }

    fn indent(&mut self, depth: usize) {
        let unit = self.pick("    ", " ");
        self.put(&unit.repeat(depth));
    }

    fn end(&mut self, note: &Option<String>) {
        if let Some(note) = note {
            self.put(self.pick("  #", " #"));
            self.put(note);
        }
        self.put("\n");
    }

    // Lines

    /// `gives` is true for the lines of a function itself.
    fn lines(&mut self, lines: &[Line], depth: usize, gives: bool) {
        let last = lines.iter().rposition(|l| !matches!(l.what, Do::Note(_)));
        for (i, line) in lines.iter().enumerate() {
            if line.gap && !self.out.is_empty() {
                self.put("\n");
            }
            // An agent's note goes above it: its lines have no other place.
            if let (Do::Agent(_), Some(note)) = (&line.what, &line.note) {
                self.indent(depth);
                self.put("#");
                self.put(note);
                self.put("\n");
            }
            self.indent(depth);
            self.statement(line, depth, gives && Some(i) == last);
        }
    }

    fn statement(&mut self, line: &Line, depth: usize, is_last: bool) {
        self.depth = depth;
        self.mark(line.at);
        match &line.what {
            Do::Note(note) => {
                self.put("#");
                self.put(note);
                self.put("\n");
                return;
            }
            Do::Func(func) => return self.func(func, depth),
            Do::Agent(agent) => return self.agent(agent, depth),
            Do::Test(name, block) => {
                self.put("test ");
                self.quoted("", &[Part::Text(name.clone())]);
                return self.block(block, depth, true, false);
            }
            Do::If(condition, block, other) => return self.choose(condition, block, other, depth),
            Do::While(condition, block) => {
                self.put("while ");
                self.value(condition, ANY);
                return self.block(block, depth, true, false);
            }
            Do::For(found) => {
                if found.is_parallel {
                    self.put("parallel ");
                }
                self.put("for ");
                self.over(&found.names, &found.over, ANY);
                return self.block(&found.block, depth, true, false);
            }
            Do::Parallel(block) => {
                self.put("parallel");
                return self.block(block, depth, false, false);
            }
            Do::Try(block, why, other) => {
                self.put("try");
                self.block(block, depth, true, false);
                self.indent(depth);
                self.put("except");
                if let Some((name, at)) = why {
                    self.put(" ");
                    self.mark(*at);
                    self.put(name);
                }
                return self.block(other, depth, true, false);
            }
            Do::Import(names) => {
                self.put("import ");
                self.names(names, self.pick(", ", " "));
            }
            Do::Group(name, inputs) => {
                self.put("group ");
                self.put(name);
                if self.is_agent() {
                    for input in inputs {
                        self.put(" ");
                        self.input(input);
                    }
                } else {
                    self.inputs(inputs);
                }
            }
            Do::Serve(tools) => {
                if !self.is_agent() {
                    self.put("serve [");
                    self.names(tools, ", ");
                    self.put("]");
                } else if tools.is_empty() {
                    self.put("serve []");
                } else {
                    self.put("serve ");
                    // "serve on b" would be a port.
                    let is_port = tools.len() > 1 && tools[0].0 == "on";
                    self.names(tools, if is_port { "," } else { " " });
                }
            }
            Do::ServeOn(place) => {
                self.put("serve on ");
                self.value(place, ANY);
            }
            Do::Word(word) => self.put(word),
            Do::Return(None) => self.put("return"),
            Do::Return(Some(value)) => {
                let is_word = matches!(&value.what, What::Name(n) if n == "pass" || n == "parallel");
                if self.is_agent() && is_last && !is_word && !matches!(value.what, What::Call(..)) {
                    self.value(value, ANY);
                } else {
                    self.put("return ");
                    self.after(value, false);
                }
            }
            Do::Assert(value) => {
                self.put("assert ");
                self.value(value, ANY);
            }
            Do::Let(name, ty, value) => {
                self.put(name);
                self.put(self.pick(" is ", ":"));
                self.ty(ty);
                if let Some(value) = value {
                    self.put(self.pick(" = ", "="));
                    self.after(value, false);
                }
            }
            Do::Set(target, sign, value) => {
                self.value(target, ANY);
                let is_one = matches!(&value.what, What::Number(n) if n == "1");
                if self.is_agent() && *sign == "+=" && is_one {
                    self.put("++");
                } else {
                    let space = self.pick(" ", "");
                    self.put(space);
                    self.put(sign);
                    self.put(space);
                    if *sign == "=" {
                        self.after(value, false);
                    } else {
                        self.value(value, ANY);
                    }
                }
            }
            Do::SetMany(names, values) => {
                self.values(names);
                self.put(self.pick(" = ", "="));
                self.values(values);
            }
            Do::Value(value) | Do::Bare(value) => {
                if matches!(value.what, What::Call(..)) {
                    self.after(value, true);
                } else {
                    // Alone on a line, these two words mean something else.
                    let is_word = matches!(&value.what, What::Name(n) if n == "pass" || n == "parallel");
                    self.value(value, if is_word && !self.is_agent() { POSTFIX + 1 } else { ANY });
                    if self.is_agent() {
                        self.put(";");
                    }
                }
            }
        }
        self.end(&line.note);
    }

    fn block(&mut self, block: &Block, depth: usize, may_join: bool, gives: bool) {
        match block.lines.as_slice() {
            [line] if self.is_agent() && may_join && block.note.is_none() && is_short(line) => {
                self.put(": ");
                self.statement(line, depth, false);
            }
            _ => {
                self.put(self.pick(":", ""));
                self.end(&block.note);
                self.lines(&block.lines, depth + 1, gives);
            }
        }
    }

    fn choose(&mut self, condition: &Node, block: &Block, other: &Otherwise, depth: usize) {
        if self.is_agent() {
            if let Some(cases) = self.as_cases(condition, block, other) {
                return self.cases(cases, depth);
            }
        }
        self.put("if ");
        self.value(condition, ANY);
        self.block(block, depth, true, false);
        let mut other = other;
        loop {
            match other {
                Otherwise::Nothing => return,
                Otherwise::Elif(line) => {
                    let Do::If(condition, block, next) = &line.what else { unreachable!("an elif is an if") };
                    self.indent(depth);
                    self.mark(line.at);
                    self.put("elif ");
                    self.value(condition, ANY);
                    self.block(block, depth, true, false);
                    other = next;
                }
                Otherwise::Else(block) => {
                    self.indent(depth);
                    self.put("else");
                    return self.block(block, depth, true, false);
                }
            }
        }
    }

    fn as_cases<'a>(&self, condition: &'a Node, block: &'a Block, other: &'a Otherwise) -> Option<Cases<'a>> {
        fn compared(condition: &Node) -> Option<(&Node, &Node)> {
            let What::Compare(one, others) = &condition.what else { return None };
            let [("==", value)] = others.as_slice() else { return None };
            let is_rest = matches!(&value.what, What::Name(n) if n == "_");
            let fits = tightness(value) >= BITS && !matches!(value.what, What::Binary("|", ..)) && !is_rest;
            fits.then_some((&**one, value))
        }
        let written = |node: &Node| self.sketch(|w| w.value(node, BITS));
        let (one, value) = compared(condition)?;
        let mut each = vec![(value, condition.at, block)];
        let mut other = other;
        let last = loop {
            match other {
                Otherwise::Nothing => break None,
                Otherwise::Else(block) => break Some(block),
                Otherwise::Elif(line) => {
                    let Do::If(condition, block, next) = &line.what else { return None };
                    let (again, value) = compared(condition)?;
                    if written(again) != written(one) {
                        return None;
                    }
                    each.push((value, condition.at, block));
                    other = next;
                }
            }
        };
        (each.len() > 1).then_some(Cases { one, each, other: last })
    }

    /// if op==
    ///  '+: x=a+b
    ///  else: x=0
    fn cases(&mut self, cases: Cases, depth: usize) {
        self.put("if ");
        self.value(cases.one, BITS);
        self.put("==\n");
        for (value, at, block) in cases.each {
            self.indent(depth + 1);
            self.mark(at);
            self.value(value, BITS);
            self.block(block, depth + 1, true, false);
        }
        if let Some(block) = cases.other {
            self.indent(depth + 1);
            self.put("else");
            self.block(block, depth + 1, true, false);
        }
    }

    // Functions, pages and agents

    fn func(&mut self, func: &Func, depth: usize) {
        let is_page = PAGES.contains(&func.word);
        let name = func.name.as_str();
        // In the agent syntax most functions need no "func" in front.
        if !self.is_agent() || func.word != "func" || STARTS.contains(&name) || NOT_WORDS.contains(&name) {
            self.put(func.word);
            self.put(" ");
        }
        self.mark(func.name_at);
        if is_page {
            self.address(name);
        } else {
            self.put(name);
        }
        if self.is_agent() {
            for input in &func.inputs {
                self.put(" ");
                self.input(input);
            }
        } else if !is_page || !func.inputs.is_empty() {
            self.inputs(&func.inputs);
        }
        if let Some(ty) = &func.gives {
            self.put(" -> ");
            self.ty(ty);
        }
        // A "pass" that only keeps a first text from being the description.
        let mut lines = func.block.lines.clone();
        let code = |lines: &[Line]| -> Vec<usize> { (0..lines.len()).filter(|i| !matches!(lines[*i].what, Do::Note(_))).take(2).collect() };
        if let [first, second] = code(&lines)[..] {
            if func.about.is_empty() && matches!(lines[first].what, Do::Word("pass")) && is_text(&lines[second]) {
                lines.remove(first);
            }
        }
        if self.is_agent() {
            if !func.about.is_empty() {
                self.put(" ");
                self.quoted("", &[Part::Text(func.about.clone())]);
            }
            self.end(&func.block.note);
        } else {
            self.put(":");
            self.end(&func.block.note);
            if !func.about.is_empty() {
                self.about(&func.about, depth + 1);
            } else if code(&lines).first().is_some_and(|first| is_text(&lines[*first])) {
                self.indent(depth + 1);
                self.put("pass\n");
            }
        }
        self.lines(&lines, depth + 1, true);
    }

    fn about(&mut self, about: &str, depth: usize) {
        for line in about.split('\n') {
            self.indent(depth);
            self.quoted("", &[Part::Text(line.to_string())]);
            self.put("\n");
        }
    }

    /// A page's address: /users/{id:int}
    fn address(&mut self, path: &str) {
        if self.is_agent() {
            let is_plain = path.starts_with('/')
                && !path.starts_with("/=")
                && !path.starts_with("//=")
                && !path.ends_with(':')
                && !path.contains(['\\', '(', '#', '"'])
                && !path.chars().any(is_unseen);
            if is_plain {
                self.put(&path.replace(' ', "\\ "));
            } else {
                self.quoted("", &[Part::Text(path.to_string())]);
            }
            return;
        }
        // {id:int} is {id is int}
        let mut out = String::new();
        let mut rest = path;
        while let Some((before, after)) = rest.split_once('{') {
            let (inside, after, close) = after.split_once('}').map_or((after, "", ""), |(inside, after)| (inside, after, "}"));
            out += &format!("{before}{{{}{close}", inside.replacen(':', " is ", 1));
            rest = after;
        }
        out += rest;
        self.quoted("", &[Part::Text(out)]);
    }

    fn agent(&mut self, agent: &Agent, depth: usize) {
        self.put("agent ");
        self.put(&agent.name);
        if self.is_agent() {
            self.put(" ");
            self.mark(agent.model_at);
            let model = agent.model.as_str();
            let is_plain = model.contains(['-', ':', '/'])
                && !model.ends_with([',', ':'])
                && !model.contains(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '#') || is_unseen(c));
            if is_plain {
                self.put(model);
            } else {
                self.quoted("", &[Part::Text(model.to_string())]);
            }
            if let Some((rounds, at)) = &agent.rounds {
                self.put(" ");
                self.mark(*at);
                self.put(rounds);
            }
            if let Some((tokens, at)) = &agent.tokens {
                self.put(" tokens=");
                self.mark(*at);
                self.put(tokens);
            }
            for tool in &agent.tools {
                self.put(" ");
                self.names(std::slice::from_ref(tool), "");
            }
            // Behind a model that reads as a sentence, a text shows it is one.
            if !agent.about.is_empty() || is_sentence(model) {
                self.put(" ");
                self.quoted("", &[Part::Text(agent.about.clone())]);
            }
            self.put("\n");
            return;
        }
        self.put(":\n");
        if !agent.about.is_empty() {
            self.about(&agent.about, depth + 1);
        }
        if !agent.model.is_empty() {
            self.indent(depth + 1);
            self.put("model: ");
            self.mark(agent.model_at);
            self.quoted("", &[Part::Text(agent.model.clone())]);
            self.put("\n");
        }
        if let Some((rounds, at)) = &agent.rounds {
            self.indent(depth + 1);
            self.put("rounds: ");
            self.mark(*at);
            self.put(rounds);
            self.put("\n");
        }
        if let Some((tokens, at)) = &agent.tokens {
            self.indent(depth + 1);
            self.put("tokens: ");
            self.mark(*at);
            self.put(tokens);
            self.put("\n");
        }
        if !agent.tools.is_empty() {
            self.indent(depth + 1);
            self.put("tools: [");
            self.names(&agent.tools, ", ");
            self.put("]\n");
        }
    }

    fn names(&mut self, names: &[(String, Place)], between: &str) {
        for (i, (name, at)) in names.iter().enumerate() {
            if i > 0 {
                self.put(between);
            }
            self.mark(*at);
            self.put(name);
        }
    }

    /// (name is str, temp is int), or in the agent syntax (name temp:int)
    fn inputs(&mut self, inputs: &[Input]) {
        self.put("(");
        for (i, input) in inputs.iter().enumerate() {
            if i > 0 {
                self.put(self.pick(", ", " "));
            }
            self.input(input);
        }
        self.put(")");
    }

    fn input(&mut self, input: &Input) {
        self.mark(input.at);
        self.put(&input.name);
        if !self.is_agent() {
            self.put(" is ");
            self.ty(&input.ty);
            if let Some(value) = &input.value {
                self.put(" = ");
                self.value(value, ANY);
            }
            return;
        }
        // Text, or what its value shows, goes without saying.
        let says = match (&input.ty, &input.value) {
            (Type::Name(name, _), None) => name != "str",
            (Type::Name(name, _), Some(value)) => type_of(value) != Some(name.as_str()),
            _ => true,
        };
        if says {
            self.put(":");
            self.ty(&input.ty);
        }
        if let Some(value) = &input.value {
            self.put("=");
            self.value(value, SIGN);
        }
    }

    fn ty(&mut self, ty: &Type) {
        match ty {
            Type::Name(name, at) => {
                self.mark(*at);
                self.put(name);
            }
            Type::List(of) => {
                self.put(self.pick("list[", "["));
                self.ty(of);
                self.put("]");
            }
            Type::Dict(key, value) => {
                self.put(self.pick("dict[", "{"));
                self.ty(key);
                self.put(self.pick(", ", " "));
                self.ty(value);
                self.put(self.pick("]", "}"));
            }
            Type::Group(inputs) => self.inputs(inputs),
        }
    }

    // Values

    /// A value that is all of a line, or follows "=" or "return".
    fn after(&mut self, value: &Node, starts_line: bool) {
        let Some((called, given, texts)) = self.without_brackets(value, starts_line) else {
            return self.value(value, ANY);
        };
        self.value(called, POSTFIX);
        for (i, (given, text)) in given.iter().zip(texts).enumerate() {
            let needs_comma = i > 0 && text.starts_with(|c: char| c.is_ascii_digit() || matches!(c, '-' | '(' | '['));
            self.put(if needs_comma { "," } else { " " });
            self.given(given, CHOICE);
        }
    }

    /// The parts of a call that can go without its brackets.
    fn without_brackets<'a>(&self, node: &'a Node, starts_line: bool) -> Option<(&'a Node, &'a [Given], Vec<String>)> {
        let What::Call(called, given) = &node.what else { return None };
        if !self.is_agent() || given.is_empty() || !matches!(called.what, What::Name(_) | What::Field(..)) {
            return None;
        }
        let first = root(called)?;
        if starts_line && STARTS.contains(&first) {
            return None;
        }
        let texts: Vec<String> = given.iter().map(|g| self.sketch(|w| w.given(g, CHOICE))).collect();
        let fits = texts.iter().all(|text| is_tight(text)) && !texts[0].starts_with('-');
        fits.then_some((&**called, given.as_slice(), texts))
    }

    fn given(&mut self, given: &Given, at_least: u8) {
        match given {
            Given::Value(value) => self.value(value, at_least),
            Given::Named(name, value, at) => {
                self.mark(*at);
                self.put(name);
                self.put("=");
                self.value(value, ANY);
            }
            Given::By(field, at) => {
                self.mark(*at);
                self.put("by=.");
                self.put(field);
            }
        }
    }

    fn values(&mut self, values: &[Node]) {
        for (i, value) in values.iter().enumerate() {
            if i > 0 {
                self.put(self.pick(", ", ","));
            }
            self.value(value, ANY);
        }
    }

    /// A sign between two values.
    fn between(&mut self, sign: &str, at: Place, is_word: bool) {
        let space = if is_word || !self.is_agent() { " " } else { "" };
        self.put(space);
        self.mark(at);
        self.put(sign);
        self.put(space);
    }

    fn value(&mut self, node: &Node, at_least: u8) {
        if tightness(node) < at_least {
            self.put("(");
            self.value(node, ANY);
            self.put(")");
            return;
        }
        match &node.what {
            What::Number(text) | What::Name(text) => {
                self.mark(node.at);
                self.put(text);
            }
            What::Word(word) => {
                self.mark(node.at);
                self.put(word);
            }
            What::Text(text) => {
                self.mark(node.at);
                if self.is_agent() && !text.is_empty() && text.chars().all(words::is_name) {
                    self.put("'");
                    self.put(text);
                } else {
                    self.quoted("", &[Part::Text(text.clone())]);
                }
            }
            What::Mixed(is_html, parts) => {
                self.mark(node.at);
                self.quoted(if *is_html { "h" } else { "f" }, parts);
            }
            What::Binary(sign, left, right) => {
                let level = tightness(node);
                self.value(left, level);
                self.between(sign, node.at, matches!(*sign, "or" | "and"));
                // "--" means nothing.
                let is_double = *sign == "-" && self.sketch(|w| w.value(right, level + 1)).starts_with('-');
                self.value(right, if is_double { POSTFIX + 1 } else { level + 1 });
            }
            What::Not(of) => {
                self.mark(node.at);
                self.put("not ");
                self.value(of, NOT);
            }
            What::Sign(sign, of) => {
                self.mark(node.at);
                self.put(sign);
                let is_double = *sign == "-" && self.sketch(|w| w.value(of, SIGN)).starts_with('-');
                self.value(of, if is_double { POSTFIX + 1 } else { SIGN });
            }
            What::Power(base, power) => {
                self.value(base, POSTFIX);
                self.between("**", node.at, false);
                self.value(power, SIGN);
            }
            What::Compare(first, others) => {
                self.value(first, BITS);
                for (sign, other) in others {
                    self.between(sign, node.at, matches!(*sign, "in" | "not in"));
                    self.value(other, BITS);
                }
            }
            What::Choose(parts) => {
                let [value, condition, other] = &**parts;
                self.value(value, OR);
                self.put(" ");
                self.mark(node.at);
                self.put("if ");
                self.value(condition, OR);
                self.put(" else ");
                self.value(other, CHOICE);
            }
            What::Convert(value, ty) => {
                self.value(value, ANY);
                self.between("->", node.at, false);
                self.ty(ty);
            }
            What::Call(called, given) => {
                self.value(called, POSTFIX);
                self.put("(");
                for (i, given) in given.iter().enumerate() {
                    if i > 0 {
                        self.put(self.pick(", ", ","));
                    }
                    self.given(given, ANY);
                }
                self.put(")");
            }
            What::Field(of, name) => {
                // 1.x would be a number.
                let is_number = matches!(of.what, What::Number(_));
                self.value(of, if is_number { POSTFIX + 1 } else { POSTFIX });
                self.put(".");
                self.mark(node.at);
                self.put(name);
            }
            What::Index(of, position) => {
                self.value(of, POSTFIX);
                self.mark(node.at);
                self.put("[");
                self.value(position, ANY);
                self.put("]");
            }
            What::Slice(of, from, to) => {
                self.value(of, POSTFIX);
                self.mark(node.at);
                self.put("[");
                if let Some(from) = from {
                    self.value(from, ANY);
                }
                self.put(":");
                if let Some(to) = to {
                    self.value(to, ANY);
                }
                self.put("]");
            }
            What::Backwards(of) => {
                self.value(of, POSTFIX);
                self.mark(node.at);
                self.put("[::-1]");
            }
            What::Group(values) => {
                self.mark(node.at);
                self.put("(");
                for (i, (name, value)) in values.iter().enumerate() {
                    if i > 0 {
                        self.put(self.pick(", ", ","));
                    }
                    self.put(name);
                    self.put(self.pick(" = ", "="));
                    self.value(value, ANY);
                }
                self.put(")");
            }
            What::List(items) => {
                self.mark(node.at);
                self.put("[");
                self.values(items);
                self.put("]");
            }
            What::Dict(items) => {
                self.mark(node.at);
                self.put("{");
                for (i, (key, value)) in items.iter().enumerate() {
                    if i > 0 {
                        self.put(self.pick(", ", ","));
                    }
                    self.value(key, ANY);
                    self.put(self.pick(": ", ":"));
                    self.value(value, ANY);
                }
                self.put("}");
            }
            What::Each(each) => {
                self.mark(node.at);
                self.put(if each.key.is_some() { "{" } else { "[" });
                if let Some(key) = &each.key {
                    self.value(key, ANY);
                    self.put(self.pick(": ", ":"));
                }
                self.value(&each.item, ANY);
                self.put(" for ");
                self.over(&each.names, &each.over, OR);
                if let Some(only) = &each.only {
                    self.put(" if ");
                    self.value(only, OR);
                }
                self.put(if each.key.is_some() { "}" } else { "]" });
            }
        }
    }

    /// The names of a loop, and what it goes over.
    fn over(&mut self, names: &[Names], over: &Node, at_least: u8) {
        for (i, group) in names.iter().enumerate() {
            if i > 0 {
                self.put(self.pick(", ", " "));
            }
            if group.in_brackets {
                self.put("(");
            }
            self.names(&group.names, self.pick(", ", " "));
            if group.in_brackets {
                self.put(")");
            }
        }
        if self.is_agent() && names.len() == 1 && !names[0].in_brackets {
            if let Some(end) = up_to(over) {
                self.put("<");
                self.mark(over.at);
                return self.value(end, BITS);
            }
        }
        self.put(" in ");
        self.value(over, at_least);
    }

    /// A text in quotes. `letter` is f or h, or nothing for one without values.
    fn quoted(&mut self, letter: &str, parts: &[Part]) {
        let is_long = !self.in_braces && is_long_text(parts);
        let pad = self.pick("    ", " ").repeat(self.depth);
        self.put(letter);
        if is_long {
            self.put("\"\"\"\n");
            self.put(&pad);
        } else {
            self.put("\"");
        }
        for (i, part) in parts.iter().enumerate() {
            match part {
                Part::Text(text) => {
                    let mut letters = text.chars().peekable();
                    while let Some(c) = letters.next() {
                        // Between """ a quote only needs a "\" if it could end the text.
                        let is_end = letters.peek().map_or(i + 1 == parts.len(), |next| *next == '"');
                        match c {
                            '\n' if is_long => {
                                self.put("\n");
                                self.put(&pad);
                            }
                            '"' if is_long && !is_end => self.put("\""),
                            '"' => self.put("\\\""),
                            '\\' => self.put("\\\\"),
                            '\n' => self.put("\\n"),
                            '\t' => self.put("\\t"),
                            '\r' => self.put("\\r"),
                            '\0' => self.put("\\0"),
                            '{' if !letter.is_empty() => self.put("{{"),
                            '}' if !letter.is_empty() => self.put("}}"),
                            c if is_unseen(c) && u32::from(c) < 0x100 => self.put(&format!("\\x{:02x}", u32::from(c))),
                            c if is_unseen(c) => self.put(&format!("\\u{:04x}", u32::from(c))),
                            c => self.put(c.encode_utf8(&mut [0; 4])),
                        }
                    }
                }
                Part::Value(value, look) => {
                    self.put("{");
                    let before = std::mem::replace(&mut self.in_braces, true);
                    // "{{" would be a brace to show.
                    let is_brace = self.sketch(|w| w.value(value, ANY)).starts_with('{');
                    self.value(value, if is_brace { POSTFIX + 1 } else { ANY });
                    self.in_braces = before;
                    if let Some(look) = look {
                        self.put(":");
                        self.put(look);
                    }
                    self.put("}");
                }
            }
        }
        self.put(if is_long { "\"\"\"" } else { "\"" });
    }
}
