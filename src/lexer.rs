use crate::error::{Result, Short, err};

#[derive(Debug, Clone, PartialEq)]
pub enum Tok {
    Int(i64),
    Float(f64),
    Str(String),
    /// f"...": text, and values to put between.
    Mixed(Vec<Piece>),
    /// h"...": the same for a piece of a web page.
    Html(Vec<Piece>),
    Name(String),
    /// Keywords and punctuation, kept as their own text.
    Sym(&'static str),
    Newline,
    Indent,
    Dedent,
    End,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Piece {
    Text(String),
    /// The words of an expression, and what comes after ":".
    Code(Vec<Token>, Option<String>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Token {
    pub tok: Tok,
    pub line: usize,
    pub col: usize,
}

const KEYWORDS: &[&str] = &[
    "func", "def", "if", "elif", "else", "while", "break", "continue", "return", "True", "False", "and", "or", "not", "is",
    "for", "in", "try", "except", "assert", "import",
];

// Longest first, so that "->" is not read as "-" then ">".
const PUNCT: &[&str] = &[
    "**=", "//=", "<<=", ">>=", "->", "**", "//", "<<", ">>", "==", "!=", "<=", ">=", "+=", "-=", "*=", "/=", "%=", "&=", "|=", "^=", "+", "-",
    "*", "/", "%", "&", "|", "^", "~", "<", ">", "=", "(", ")", "[", "]", "{", "}", ",", ":", ".",
];

pub fn is_sign(text: &str) -> bool {
    PUNCT.contains(&text)
}

/// Signs from other languages, and what to write instead.
fn foreign_sign(rest: &str, before: Option<&Token>) -> Option<(String, String)> {
    let instead = |new: &str, old: &str| Some((format!("write \"{new}\" instead of \"{old}\""), format!("{old} -> {new}")));
    let ends = |rest: &str| rest.trim_start().is_empty() || rest.trim_start().starts_with('#');
    for (sign, new) in [("++", "+="), ("--", "-=")] {
        if let (Some(after), Some(Token { tok: Tok::Name(name), .. })) = (rest.strip_prefix(sign), before) {
            if ends(after) {
                return instead(&format!("{name} {new} 1"), &format!("{name}{sign}"));
            }
        }
    }
    let starts_line = before.is_none_or(|t| matches!(t.tok, Tok::Newline | Tok::Indent | Tok::Dedent));
    match rest {
        _ if starts_line && (rest.starts_with("//") || rest.starts_with("/*")) => {
            Some(("a note starts with \"#\"".into(), format!("{} -> #", &rest[..2])))
        }
        _ if rest.starts_with("&&") => instead("and", "&&"),
        _ if rest.starts_with("||") => instead("or", "||"),
        _ if rest.starts_with('!') && !rest.starts_with("!=") => instead("not", "!"),
        _ if rest.starts_with(":=") => {
            Some(("give the name its value on a line of its own first".into(), ":= -> own line with =".into()))
        }
        _ if rest.starts_with("===") => instead("==", "==="),
        _ if rest.starts_with("!==") => instead("!=", "!=="),
        _ if rest.starts_with("<>") => instead("!=", "<>"),
        _ if rest.starts_with("=>") => Some(("there is no \"=>\"; write a func".into(), "no =>; use func".into())),
        _ if rest.starts_with("@tool") => instead("tool name(...)", "@tool"),
        _ if ["r\"", "r'"].iter().any(|raw| rest.starts_with(raw)) => {
            Some(("leave out the \"r\", and write \"\\\\\" for each \"\\\"".into(), "no r\"...\"; double each \\".into()))
        }
        _ if ["b\"", "b'"].iter().any(|bytes| rest.starts_with(bytes)) => Some(("leave out the \"b\"".into(), "no b\"...\"".into())),
        _ if rest.starts_with(';') => Some(("start a new line instead of using \";\"".into(), "; -> new line".into())),
        _ => None,
    }
}

/// `before` is added to each line number.
pub fn lex(source: &str, before: usize) -> Result<Vec<Token>> {
    let mut out: Vec<Token> = Vec::new();
    let mut indents = vec![0usize];
    let mut open_brackets = 0usize;
    let mut last_line = before + 1;

    let mut at = Place { line: before, col: 1 };
    let mut lines = source.lines();

    while let Some(text) = lines.next() {
        at.line += 1;
        let line = at.line;
        let body = text.trim_start_matches([' ', '\t']);
        if body.is_empty() || body.starts_with('#') {
            continue;
        }
        let lead = &text[..text.len() - body.len()];
        if open_brackets == 0 {
            if lead.contains('\t') {
                return err(line, 1, "indent with spaces, not tabs");
            }
            let width = lead.len();
            if width > *indents.last().unwrap() {
                indents.push(width);
                out.push(Token { tok: Tok::Indent, line, col: width + 1 });
            }
            while width < *indents.last().unwrap() {
                indents.pop();
                out.push(Token { tok: Tok::Dedent, line, col: width + 1 });
            }
            if width != *indents.last().unwrap() {
                return err(line, width + 1, "this indentation does not line up with any line above");
            }
        }

        at.col = lead.len() + 1;
        words(body, &mut at, &mut lines, &mut open_brackets, &mut out)?;
        last_line = at.line;
        if open_brackets == 0 {
            out.push(Token { tok: Tok::Newline, line: at.line, col: at.col });
        }
    }
    if open_brackets > 0 {
        return err(last_line, 1, "a \"(\", \"[\" or \"{\" was never closed");
    }
    for _ in 1..indents.len() {
        out.push(Token { tok: Tok::Dedent, line: last_line, col: 1 });
    }
    out.push(Token { tok: Tok::End, line: last_line, col: 1 });
    Ok(out)
}

#[derive(Clone, Copy)]
struct Place {
    line: usize,
    col: usize,
}

/// The words of one line. Ends with `at` behind the last one. A long text takes
/// more lines from `lines`.
fn words<'a>(mut rest: &'a str, at: &mut Place, lines: &mut dyn Iterator<Item = &'a str>, open: &mut usize, out: &mut Vec<Token>) -> Result<()> {
    while let Some(c) = rest.chars().next() {
        if c == ' ' || c == '\t' {
            rest = &rest[1..];
            at.col += 1;
            continue;
        }
        if c == '#' {
            break;
        }
        let Place { line, col } = *at;
        if let Some((msg, short)) = foreign_sign(rest, out.last()) {
            return err(line, col, msg).short(short);
        }
        let is_mixed = ["f\"", "f'", "h\"", "h'"].iter().any(|start| rest.starts_with(start));
        if ["\"\"\"", "'''"].iter().any(|quotes| rest[usize::from(is_mixed)..].starts_with(quotes)) {
            let (tok, after) = long_text(rest, is_mixed, at, lines)?;
            out.push(Token { tok, line, col });
            rest = after;
            continue;
        }
        let used;
        let tok;
        if is_mixed || c == '"' || c == '\'' {
            (tok, used) = text_token(rest, is_mixed, line, col)?;
        } else if c.is_ascii_digit() {
            (tok, used) = number_token(rest, line, col)?;
        } else if c.is_alphabetic() || c == '_' {
            used = rest.find(|c: char| !(c.is_alphanumeric() || c == '_')).unwrap_or(rest.len());
            let word = &rest[..used];
            tok = match KEYWORDS.iter().find(|k| **k == word) {
                Some(k) => Tok::Sym(k),
                None => Tok::Name(word.to_string()),
            };
        } else if let Some(p) = PUNCT.iter().find(|p| rest.starts_with(**p)) {
            used = p.len();
            tok = Tok::Sym(p);
            match *p {
                "(" | "[" | "{" => *open += 1,
                ")" | "]" | "}" => *open = open.saturating_sub(1),
                _ => {}
            }
        } else {
            let msg = match c {
                '\u{201c}' | '\u{201d}' | '\u{201e}' | '\u{2018}' | '\u{2019}' => format!("{c} is a curly quote; use a plain one: \" or '"),
                '\u{2013}' | '\u{2014}' | '\u{2212}' => format!("{c} is a long dash; write minus as -"),
                _ if c.is_whitespace() || c.is_control() || matches!(c, '\u{200b}'..='\u{200f}' | '\u{feff}') => {
                    format!("there is an invisible character here (U+{:04X}); delete it, and type a space if one is needed", u32::from(c))
                }
                _ => format!("\"{c}\" means nothing here"),
            };
            return err(line, col, msg);
        }
        out.push(Token { tok, line, col });
        at.col += rest[..used].chars().count();
        rest = &rest[used..];
    }
    Ok(())
}

/// Text in quotes, or f"Hello {name}". Returns it with the number of bytes read.
fn text_token(rest: &str, is_mixed: bool, line: usize, col: usize) -> Result<(Tok, usize)> {
    let start = usize::from(is_mixed);
    let quote = rest[start..].chars().next().unwrap();
    let mut made = Made { is_mixed, is_html: is_mixed && rest.starts_with('h'), ..Default::default() };
    match made.read(&rest[start + 1..], Some(quote), line, col + start + 1)? {
        End::Quote(used) => Ok((made.token(), start + 1 + used)),
        _ => err(line, col, "this text is missing its closing quote").short("missing closing quote"),
    }
}

/// Text in three quotes, which can have many lines. The spaces that all lines
/// after the first start with are left out, and so is the first line if it is
/// empty. Returns it with what follows it on its last line.
fn long_text<'a>(rest: &'a str, is_mixed: bool, at: &mut Place, more: &mut dyn Iterator<Item = &'a str>) -> Result<(Tok, &'a str)> {
    let start = usize::from(is_mixed) + 3;
    let quotes = &rest[start - 3..start];
    let first = *at;
    let mut lines: Vec<(&str, Place)> = Vec::new();
    let mut text = &rest[start..];
    at.col += start;
    let after = loop {
        let end = end_of(text, quotes);
        let own = &text[..end.unwrap_or(text.len())];
        lines.push((own, *at));
        if let Some(end) = end {
            at.col += own.chars().count() + 3;
            break &text[end + 3..];
        }
        let Some(next) = more.next() else {
            return err(first.line, first.col, format!("this text is missing its closing {quotes}"))
                .short(format!("missing closing {quotes}"));
        };
        text = next;
        *at = Place { line: at.line + 1, col: 1 };
    };

    let last = lines.len() - 1;
    let spaces = |text: &str| text.len() - text.trim_start_matches([' ', '\t']).len();
    let is_empty = |text: &str| spaces(text) == text.len();
    let counted = lines.iter().enumerate().skip(1).filter(|(i, (text, _))| *i == last || !is_empty(text));
    let shared = counted.map(|(_, (text, _))| spaces(text)).min().unwrap_or(0);
    for (text, place) in lines.iter_mut().skip(1) {
        let left_out = if is_empty(text) { text.len() } else { shared };
        *text = &text[left_out..];
        place.col += left_out;
    }
    if last > 0 && is_empty(lines[0].0) {
        lines.remove(0);
    }

    let mut made = Made { is_mixed, is_html: is_mixed && rest.starts_with('h'), ..Default::default() };
    let count = lines.len();
    for (i, (text, place)) in lines.into_iter().enumerate() {
        // A backslash at the end of a line joins it to the next one.
        let is_joined = matches!(made.read(text, None, place.line, place.col)?, End::Backslash);
        if !is_joined && i + 1 < count {
            made.text.push('\n');
        }
    }
    Ok((made.token(), after))
}

/// Where the closing quotes are.
fn end_of(text: &str, quotes: &str) -> Option<usize> {
    let mut letters = text.char_indices();
    while let Some((at, c)) = letters.next() {
        if c == '\\' {
            letters.next();
        } else if text[at..].starts_with(quotes) {
            return Some(at);
        }
    }
    None
}

/// A text while it is being read.
#[derive(Default)]
struct Made {
    is_mixed: bool,
    is_html: bool,
    pieces: Vec<Piece>,
    text: String,
}

/// Why reading stopped.
enum End {
    /// At the closing quote; this many bytes were read, with the quote.
    Quote(usize),
    Line,
    /// The last thing was a backslash.
    Backslash,
}

impl Made {
    /// Read up to the closing quote, or to the end.
    fn read(&mut self, rest: &str, quote: Option<char>, line: usize, col: usize) -> Result<End> {
        let mut at = 0;
        while let Some(c) = rest[at..].chars().next() {
            let after = &rest[at + c.len_utf8()..];
            let here = col + rest[..at].chars().count();
            match c {
                _ if Some(c) == quote => return Ok(End::Quote(at + 1)),
                '\\' if after.is_empty() => return Ok(End::Backslash),
                '\\' => {
                    let (letter, used) = escaped(after, line, here)?;
                    self.text.push(letter);
                    at += 1 + used;
                }
                '{' | '}' if self.is_mixed && after.starts_with(c) => {
                    self.text.push(c);
                    at += 2;
                }
                '}' if self.is_mixed => {
                    return err(line, here, "this \"}\" has no \"{\"; to show a \"}\", write \"}}\"").short("} -> }}");
                }
                '{' if self.is_mixed => {
                    let (code, look, size) = inside(after, line, here)?;
                    let mut tokens = Vec::new();
                    words(code, &mut Place { line, col: here + 1 }, &mut std::iter::empty(), &mut 0, &mut tokens)?;
                    if tokens.is_empty() {
                        return err(line, here, "put a value between \"{\" and \"}\"; to show a \"{\", write \"{{\"").short("empty {}");
                    }
                    tokens.push(Token { tok: Tok::End, line, col: here + 1 + code.chars().count() });
                    self.pieces.push(Piece::Text(std::mem::take(&mut self.text)));
                    self.pieces.push(Piece::Code(tokens, look.map(str::to_string)));
                    at += 1 + size;
                }
                _ => {
                    self.text.push(c);
                    at += c.len_utf8();
                }
            }
        }
        Ok(End::Line)
    }

    fn token(mut self) -> Tok {
        if !self.is_mixed {
            return Tok::Str(self.text);
        }
        self.pieces.push(Piece::Text(self.text));
        if self.is_html { Tok::Html(self.pieces) } else { Tok::Mixed(self.pieces) }
    }
}

/// What is between "{" and "}" in f"...": the value, what follows ":", and how
/// many bytes that is with the "}".
fn inside(rest: &str, line: usize, col: usize) -> Result<(&str, Option<&str>, usize)> {
    let (mut depth, mut quote, mut colon) = (0, None, None);
    let mut letters = rest.char_indices();
    while let Some((at, c)) = letters.next() {
        match (quote, c) {
            (Some(_), '\\') => {
                letters.next();
            }
            (Some(q), _) if q == c => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') if colon.is_none() => quote = Some(c),
            (None, '(' | '[' | '{') => depth += 1,
            (None, '}') if depth == 0 => {
                let end = colon.unwrap_or(at);
                return Ok((&rest[..end], colon.map(|colon| &rest[colon + 1..at]), at + 1));
            }
            (None, ')' | ']' | '}') => depth -= 1,
            (None, ':') if depth == 0 => {
                colon.get_or_insert(at);
            }
            _ => {}
        }
    }
    err(line, col, "this \"{\" is never closed; to show a \"{\", write \"{{\"").short("{ not closed")
}

/// The letter that a backslash and what comes after it stand for, and how many
/// bytes that takes after the backslash.
fn escaped(after: &str, line: usize, col: usize) -> Result<(char, usize)> {
    let c = after.chars().next().unwrap();
    let digits = match c {
        'n' => return Ok(('\n', 1)),
        't' => return Ok(('\t', 1)),
        'r' => return Ok(('\r', 1)),
        '0' => return Ok(('\0', 1)),
        '\\' | '"' | '\'' => return Ok((c, 1)),
        'x' => 2,
        'u' => 4,
        'U' => 8,
        _ => {
            return err(line, col, format!("\"\\{c}\" means nothing inside text; to show a \"\\\", write \"\\\\\""))
                .short(format!("\\{c} -> \\\\{c}"));
        }
    };
    let code = after.get(1..1 + digits).filter(|code| code.chars().all(|c| c.is_ascii_hexdigit()));
    match code.and_then(|code| u32::from_str_radix(code, 16).ok()).and_then(char::from_u32) {
        Some(letter) => Ok((letter, 1 + digits)),
        None => {
            let example = match c {
                'x' => "\\x41",
                'u' => "\\u00e9",
                _ => "\\U0001f600",
            };
            err(line, col, format!("\"\\{c}\" needs the {digits} digits of a letter's number, like \"{example}\""))
                .short(format!("\\{c} needs {digits} hex digits"))
        }
    }
}

fn number_token(rest: &str, line: usize, col: usize) -> Result<(Tok, usize)> {
    let of = |base: u32| move |s: &str| s.find(|c: char| !(c.is_digit(base) || c == '_')).unwrap_or(s.len());
    for (start, base, example) in [("0x", 16, "0xff"), ("0b", 2, "0b101"), ("0o", 8, "0o17")] {
        if !rest.get(..2).is_some_and(|two| two.eq_ignore_ascii_case(start)) {
            continue;
        }
        let used = 2 + of(base)(&rest[2..]);
        let clean = rest[2..used].replace('_', "");
        if clean.is_empty() || rest[used..].starts_with(|c: char| c.is_alphanumeric()) {
            return err(line, col, format!("after \"{start}\" come the digits of a number, like {example}")).short(format!("{start}: like {example}"));
        }
        return match i64::from_str_radix(&clean, base) {
            Ok(n) => Ok((Tok::Int(n), used)),
            Err(_) => err(line, col, "this number is too big for an int"),
        };
    }
    let digits = of(10);
    let mut used = digits(rest);
    let mut float = false;
    if rest[used..].starts_with('.') && rest[used + 1..].starts_with(|c: char| c.is_ascii_digit()) {
        float = true;
        used += 1 + digits(&rest[used + 1..]);
    }
    if rest[used..].starts_with(['e', 'E']) {
        let mut at = used + 1;
        if rest[at..].starts_with(['+', '-']) {
            at += 1;
        }
        if rest[at..].starts_with(|c: char| c.is_ascii_digit()) {
            float = true;
            used = at + digits(&rest[at..]);
        }
    }
    let clean = rest[..used].replace('_', "");
    let tok = if float {
        Tok::Float(clean.parse().unwrap())
    } else {
        match clean.parse() {
            Ok(n) => Tok::Int(n),
            Err(_) => return err(line, col, "this number is too big for an int"),
        }
    };
    Ok((tok, used))
}
