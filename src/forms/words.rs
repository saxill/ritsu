//! The words of a program, in either syntax. Unlike the compiler's own lexer,
//! this keeps notes, empty lines, and numbers as they were written.

use super::{Form, Node, PAGES, Part, Place, What, read};
use crate::error::{Result, Short, err};

#[derive(Debug, Clone)]
pub enum Word {
    Name(String),
    /// Signs, and the words of the language.
    Sign(&'static str),
    /// A number or a text.
    Value(Node),
    /// A note behind something.
    Note(String),
    /// A note on a line of its own.
    OwnNote(String),
    /// An empty line.
    Gap,
    NewLine,
    Indent,
    Dedent,
    End,
}

#[derive(Debug, Clone)]
pub struct Token {
    pub word: Word,
    /// Whether there is a space in front of it.
    pub spaced: bool,
    pub at: Place,
}

const KEYWORDS: [&str; 22] = [
    "func", "def", "if", "elif", "else", "while", "break", "continue", "return", "True", "False", "and", "or", "not", "is", "for", "in", "try",
    "except", "assert", "import", "pass",
];

/// Longest first.
const SIGNS: [&str; 45] = [
    "**=", "//=", "<<=", ">>=", "->", "++", "**", "//", "<<", ">>", "==", "!=", "<=", ">=", "+=", "-=", "*=", "/=", "%=", "&=", "|=", "^=", "+",
    "-", "*", "/", "%", "&", "|", "^", "~", "<", ">", "=", "(", ")", "[", "]", "{", "}", ",", ":", ".", ";", "!",
];

#[derive(Clone, Copy)]
struct Letter {
    c: char,
    at: Place,
}

/// All words of a program.
pub fn all(source: &str, form: Form) -> Result<Vec<Token>> {
    let source = source.strip_prefix('\u{feff}').unwrap_or(source);
    let mut letters = Vec::with_capacity(source.len());
    for (line, text) in source.lines().enumerate() {
        letters.extend(text.chars().chain(['\n']).enumerate().map(|(col, c)| Letter { c, at: (line + 1, col + 1) }));
    }
    let mut reader = Reader { letters: &letters, next: 0, form, inside: false };
    let mut out: Vec<Token> = Vec::new();
    let mut indents = vec![0];
    // Notes on lines of their own, with how far they are to the right, and
    // whether an empty line is above.
    let mut notes: Vec<(String, usize, bool, Place)> = Vec::new();
    let mut gap = false;
    loop {
        let width = reader.skip(' ');
        let at = reader.place();
        match reader.letter(0) {
            Some('\n') => {
                reader.next += 1;
                gap = true;
                continue;
            }
            Some('#') => {
                notes.push((reader.note(), width, std::mem::take(&mut gap), at));
                continue;
            }
            Some('\t') => return err(at.0, 1, "indent with spaces, not tabs"),
            _ => {}
        }
        let is_end = reader.letter(0).is_none();
        let width = if is_end { 0 } else { width };
        let mut words = Vec::new();
        if !is_end {
            reader.line(&mut words)?;
        }
        let add = |out: &mut Vec<Token>, word, at| out.push(Token { word, spaced: false, at });
        let goes_on = matches!(words.first(), Some(Token { word: Word::Sign("else" | "elif" | "except"), .. }));
        if width > *indents.last().unwrap() {
            indents.push(width);
            add(&mut out, Word::Indent, at);
        }
        for (note, to_the_right, gap, at) in notes.drain(..) {
            while !goes_on && *indents.last().unwrap() > width.max(to_the_right) {
                indents.pop();
                add(&mut out, Word::Dedent, at);
            }
            if gap {
                add(&mut out, Word::Gap, at);
            }
            add(&mut out, Word::OwnNote(note), at);
            add(&mut out, Word::NewLine, at);
        }
        while width < *indents.last().unwrap() {
            indents.pop();
            add(&mut out, Word::Dedent, at);
        }
        if width != *indents.last().unwrap() {
            return err(at.0, width + 1, "this indentation does not line up with any line above");
        }
        if is_end {
            add(&mut out, Word::End, at);
            return Ok(out);
        }
        if std::mem::take(&mut gap) && !goes_on {
            add(&mut out, Word::Gap, at);
        }
        // A note between brackets goes above the line.
        let last = words.len().saturating_sub(1);
        for (i, token) in words.iter().enumerate() {
            if let (Word::Note(note), true) = (&token.word, i < last) {
                add(&mut out, Word::OwnNote(note.clone()), token.at);
                add(&mut out, Word::NewLine, token.at);
            }
        }
        out.extend(words.into_iter().enumerate().filter(|(i, t)| *i == last || !matches!(t.word, Word::Note(_))).map(|(_, t)| t));
        add(&mut out, Word::NewLine, reader.place());
    }
}

struct Reader<'a> {
    letters: &'a [Letter],
    next: usize,
    form: Form,
    /// Between "{" and "}" in a text.
    inside: bool,
}

pub fn is_name(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

impl Reader<'_> {
    fn letter(&self, ahead: usize) -> Option<char> {
        self.letters.get(self.next + ahead).map(|l| l.c)
    }

    fn place(&self) -> Place {
        self.letters.get(self.next).or(self.letters.last()).map_or((1, 1), |l| l.at)
    }

    fn fail<T>(&self, msg: impl Into<String>) -> Result<T> {
        let (line, col) = self.place();
        err(line, col, msg)
    }

    fn starts(&self, text: &str) -> bool {
        text.chars().enumerate().all(|(i, c)| self.letter(i) == Some(c))
    }

    /// Move on as long as this letter comes. Says how many there were.
    fn skip(&mut self, c: char) -> usize {
        let start = self.next;
        while self.letter(0) == Some(c) {
            self.next += 1;
        }
        self.next - start
    }

    fn take(&mut self, is_part: impl Fn(char) -> bool) -> String {
        let start = self.next;
        while self.letter(0).is_some_and(&is_part) {
            self.next += 1;
        }
        self.letters[start..self.next].iter().map(|l| l.c).collect()
    }

    /// From "#" to the end of the line. On a line of its own, that end goes too.
    fn note(&mut self) -> String {
        self.next += 1;
        let note = self.take(|c| c != '\n').trim_end().to_string();
        self.next += 1;
        note
    }

    /// One line, with those it goes on over in brackets and texts, and its end.
    fn line(&mut self, out: &mut Vec<Token>) -> Result<()> {
        if self.form == Form::Agent {
            self.header(out)?;
        }
        let start = self.place();
        let mut open = Vec::new();
        loop {
            match self.letter(0) {
                None if self.inside => return Ok(()),
                None => {
                    let (line, col) = open.last().copied().unwrap_or(start);
                    return err(line, col, "a \"(\", \"[\" or \"{\" was never closed");
                }
                Some('\n') if open.is_empty() && !self.inside => {
                    self.next += 1;
                    return Ok(());
                }
                _ => {}
            }
            let start = self.next;
            while matches!(self.letter(0), Some(' ' | '\t')) || self.letter(0) == Some('\n') && !open.is_empty() {
                self.next += 1;
            }
            let (spaced, at) = (self.next > start, self.place());
            if matches!(self.letter(0), None | Some('\n')) {
                continue;
            }
            if self.letter(0) == Some('#') {
                let note = self.note();
                // The line still has to end.
                self.next -= 1;
                out.push(Token { word: Word::Note(note), spaced, at });
                continue;
            }
            let word = self.word()?;
            match word {
                Word::Sign("(" | "[" | "{") => open.push(at),
                Word::Sign(")" | "]" | "}") => {
                    open.pop();
                }
                _ => {}
            }
            // 'one'two' would be read as two texts.
            let is_value = |word: &Word| matches!(word, Word::Value(_) | Word::Name(_));
            if self.form == Form::Agent && !spaced && is_value(&word) && out.last().is_some_and(|last| is_value(&last.word)) {
                return err(at.0, at.1, "put a space between these two").short("missing space");
            }
            out.push(Token { word, spaced, at });
        }
    }

    /// What needs no quotes in the agent syntax: the address of a page and the
    /// model of an agent.
    fn header(&mut self, out: &mut Vec<Token>) -> Result<()> {
        let start = self.next;
        let at = self.place();
        let word = self.take(is_name);
        let mut add = |word, at, spaced| out.push(Token { word, spaced, at });
        let is_page = PAGES.contains(&word.as_str());
        if at.1 == 1 && (is_page || word == "agent") && self.skip(' ') > 0 {
            let place = self.place();
            // "page /= 2" and "page //= 2" change a number.
            if is_page && self.letter(0) == Some('/') && !self.starts("/=") && !self.starts("//=") {
                let mut path = String::new();
                // Up to a space that has no "\" in front.
                while let Some(c) = self.letter(0).filter(|c| !matches!(c, ' ' | '\n')) {
                    let is_escaped = c == '\\' && self.letter(1) == Some(' ');
                    path.push(if is_escaped { ' ' } else { c });
                    self.next += 1 + usize::from(is_escaped);
                }
                if path.contains('(') {
                    let msg = format!("the address ends at a space; put what it takes behind that, like {word} /notes text");
                    return err(place.0, place.1, msg).short(format!("{word} /address input"));
                }
                if path.ends_with(':') {
                    return err(place.0, place.1, "leave out the \":\" behind the address; the lines of a page go below it").short("no : after the address");
                }
                add(Word::Name(word), at, false);
                add(Word::Value(Node { what: What::Text(path), at: place }), place, true);
                return Ok(());
            }
            if !is_page {
                let name = self.take(is_name);
                if !name.is_empty() && self.skip(' ') > 0 && self.letter(0).is_some_and(is_name) {
                    let model_at = self.place();
                    let model = self.take(|c| !c.is_whitespace() && !matches!(c, '"' | '\'' | '#'));
                    // Without a sign like these, it is not a model's name.
                    if model.contains(['-', ':', '/']) {
                        if model.ends_with([',', ':']) {
                            let msg = "part the words of an agent line with spaces, not commas or \":\"";
                            return err(model_at.0, model_at.1, msg).short("no comma or : after the model");
                        }
                        add(Word::Name(word), at, false);
                        add(Word::Name(name), place, true);
                        add(Word::Value(Node { what: What::Text(model), at: model_at }), model_at, true);
                        return Ok(());
                    }
                }
            }
        }
        self.next = start;
        Ok(())
    }

    fn word(&mut self) -> Result<Word> {
        let at = self.place();
        let c = self.letter(0).unwrap();
        let node = |what| Ok(Word::Value(Node { what, at }));
        if self.form == Form::Agent && c == '\'' {
            self.next += 1;
            let text = self.take(is_name);
            if text.is_empty() {
                return err(at.0, at.1, "a text in ' is one word, like 'Delhi; write others in \"...\"").short("use 'word or \"...\"");
            }
            // A closing quote changes nothing.
            if self.letter(0) == Some('\'') {
                self.next += 1;
            }
            return node(What::Text(text));
        }
        let kind = matches!(c, 'f' | 'h') && matches!(self.letter(1), Some('"' | '\''));
        if kind || matches!(c, '"' | '\'') {
            return Ok(Word::Value(Node { what: self.text(kind.then_some(c))?, at }));
        }
        if c.is_ascii_digit() {
            return node(What::Number(self.number()));
        }
        if c.is_alphabetic() || c == '_' {
            let word = self.take(is_name);
            return Ok(match KEYWORDS.iter().find(|known| **known == word) {
                Some(&"pass") | None => Word::Name(word),
                Some(known) => Word::Sign(known),
            });
        }
        match SIGNS.iter().find(|sign| self.starts(sign)) {
            Some(sign) => {
                self.next += sign.len();
                Ok(Word::Sign(sign))
            }
            None => self.fail(format!("\"{c}\" means nothing here")),
        }
    }

    fn number(&mut self) -> String {
        if self.letter(0) == Some('0') && self.letter(1).is_some_and(|c| matches!(c.to_ascii_lowercase(), 'x' | 'b' | 'o')) {
            return self.take(|c| c.is_ascii_alphanumeric() || c == '_');
        }
        let digits = |reader: &mut Self| reader.take(|c| c.is_ascii_digit() || c == '_');
        let is_digit = |c: Option<char>| c.is_some_and(|c| c.is_ascii_digit());
        let mut out = digits(self);
        if self.letter(0) == Some('.') && is_digit(self.letter(1)) {
            self.next += 1;
            out = out + "." + &digits(self);
        }
        let sign = usize::from(matches!(self.letter(1), Some('+' | '-')));
        if matches!(self.letter(0), Some('e' | 'E')) && is_digit(self.letter(1 + sign)) {
            out.extend(self.letters[self.next..=self.next + sign].iter().map(|l| l.c));
            self.next += 1 + sign;
            out += &digits(self);
        }
        out
    }

    /// Text in quotes. `kind` is the letter in front of it.
    fn text(&mut self, kind: Option<char>) -> Result<What> {
        let at = self.place();
        self.next += usize::from(kind.is_some());
        let quote = self.letter(0).unwrap();
        let is_long = self.letter(1) == Some(quote) && self.letter(2) == Some(quote);
        let quotes = if is_long { 3 } else { 1 };
        self.next += quotes;
        let is_mixed = kind.is_some();
        let start = self.next;
        // Find its end.
        while !(0..quotes).all(|i| self.letter(i) == Some(quote)) {
            match self.letter(0) {
                None => return err(at.0, at.1, "this text is missing its closing quote").short("missing closing quote"),
                Some('\n') if !is_long => return err(at.0, at.1, "this text is missing its closing quote").short("missing closing quote"),
                Some('\\') => self.next += 2,
                Some(c @ ('{' | '}')) if is_mixed && self.letter(1) == Some(c) => self.next += 2,
                Some('{') if is_mixed && !is_long => {
                    let end = self.inside(self.next + 1)?.1;
                    self.next = end + 1;
                }
                _ => self.next += 1,
            }
        }
        let letters = &self.letters[start..self.next];
        self.next += quotes;
        let letters = if is_long { without_indent(letters) } else { letters.to_vec() };
        let mut inner = Reader { letters: &letters, next: 0, form: self.form, inside: false };
        let parts = inner.parts(is_mixed)?;
        Ok(match (kind, parts.as_slice()) {
            (Some('h'), _) => What::Mixed(true, parts),
            (_, []) => What::Text(String::new()),
            (_, [Part::Text(text)]) => What::Text(text.clone()),
            _ => What::Mixed(false, parts),
        })
    }

    /// The text and the values of what is between quotes.
    fn parts(&mut self, is_mixed: bool) -> Result<Vec<Part>> {
        let mut parts = Vec::new();
        let mut text = String::new();
        while let Some(c) = self.letter(0) {
            match c {
                '\\' if self.letter(1) == Some('\n') => self.next += 2,
                '\\' => text.push(self.escaped()?),
                '{' | '}' if is_mixed && self.letter(1) == Some(c) => {
                    text.push(c);
                    self.next += 2;
                }
                '}' if is_mixed => return self.fail("this \"}\" has no \"{\"; to show a \"}\", write \"}}\"").short("} -> }}"),
                '{' if is_mixed => {
                    let (colon, end) = self.inside(self.next + 1)?;
                    let code = &self.letters[self.next + 1..colon.unwrap_or(end)];
                    let look = colon.map(|colon| self.letters[colon + 1..end].iter().map(|l| l.c).collect());
                    let mut tokens = Vec::new();
                    Reader { letters: code, next: 0, form: self.form, inside: true }.line(&mut tokens)?;
                    if tokens.is_empty() {
                        return self.fail("put a value between \"{\" and \"}\"; to show a \"{\", write \"{{\"").short("empty {}");
                    }
                    let value = read::value(tokens, self.letters[end].at, self.form)?;
                    if !text.is_empty() {
                        parts.push(Part::Text(std::mem::take(&mut text)));
                    }
                    parts.push(Part::Value(value, look));
                    self.next = end + 1;
                }
                _ => {
                    text.push(c);
                    self.next += 1;
                }
            }
        }
        if !text.is_empty() {
            parts.push(Part::Text(text));
        }
        Ok(parts)
    }

    /// From behind a "{": where its ":" is, if it has one, and its "}".
    fn inside(&self, from: usize) -> Result<(Option<usize>, usize)> {
        let (mut depth, mut quote, mut colon) = (0, None, None);
        let mut at = from;
        while let Some(Letter { c, .. }) = self.letters.get(at).copied().filter(|l| l.c != '\n') {
            match (quote, c) {
                (Some(_), '\\') => at += 1,
                (Some(q), _) if q == c => quote = None,
                (Some(_), _) => {}
                (None, '"') if colon.is_none() => quote = Some(c),
                (None, '\'') if colon.is_none() && self.form == Form::Human => quote = Some(c),
                (None, '(' | '[' | '{') => depth += 1,
                (None, '}') if depth == 0 => return Ok((colon, at)),
                (None, ')' | ']' | '}') => depth -= 1,
                (None, ':') if depth == 0 && colon.is_none() => colon = Some(at),
                _ => {}
            }
            at += 1;
        }
        let (line, col) = self.letters[from - 1].at;
        err(line, col, "this \"{\" is never closed; to show a \"{\", write \"{{\"").short("{ not closed")
    }

    /// The letter that a backslash and what comes after it stand for.
    fn escaped(&mut self) -> Result<char> {
        let c = self.letter(1).unwrap_or(' ');
        let digits = match c {
            'x' => 2,
            'u' => 4,
            'U' => 8,
            _ => {
                let letter = match c {
                    'n' => '\n',
                    't' => '\t',
                    'r' => '\r',
                    '0' => '\0',
                    '\\' | '"' | '\'' => c,
                    _ => return self.fail(format!("\"\\{c}\" means nothing inside text; to show a \"\\\", write \"\\\\\"")).short(format!("\\{c} -> \\\\{c}")),
                };
                self.next += 2;
                return Ok(letter);
            }
        };
        let code: String = (2..2 + digits).filter_map(|i| self.letter(i)).take_while(char::is_ascii_hexdigit).collect();
        match u32::from_str_radix(&code, 16).ok().filter(|_| code.len() == digits).and_then(char::from_u32) {
            Some(letter) => {
                self.next += 2 + digits;
                Ok(letter)
            }
            None => self.fail(format!("\"\\{c}\" needs the {digits} digits of a letter's number")).short(format!("\\{c} needs {digits} hex digits")),
        }
    }
}

/// A long text without the spaces that all its lines after the first start
/// with, and without its first line if that is empty.
fn without_indent(letters: &[Letter]) -> Vec<Letter> {
    let mut lines: Vec<&[Letter]> = letters.split_inclusive(|l| l.c == '\n').collect();
    if letters.last().is_none_or(|l| l.c == '\n') {
        lines.push(&[]);
    }
    let last = lines.len() - 1;
    let spaces = |line: &[Letter]| line.iter().take_while(|l| matches!(l.c, ' ' | '\t')).count();
    let is_empty = |line: &[Letter]| line.get(spaces(line)).is_none_or(|l| l.c == '\n');
    let counted = lines.iter().enumerate().skip(1).filter(|(i, line)| *i == last || !is_empty(line));
    let shared = counted.map(|(_, line)| spaces(line)).min().unwrap_or(0);
    let mut out = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        if i == 0 && last > 0 && is_empty(line) {
            continue;
        }
        let left_out = if i == 0 { 0 } else if is_empty(line) { spaces(line) } else { shared };
        out.extend_from_slice(&line[left_out..]);
    }
    out
}
