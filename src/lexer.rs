use crate::error::{Result, Short, err};

#[derive(Debug, Clone, PartialEq)]
pub enum Tok {
    Int(i64),
    Float(f64),
    Str(String),
    /// f"...": text, and values to put between.
    Mixed(Vec<Piece>),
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
    "->", "**", "//", "==", "!=", "<=", ">=", "+=", "-=", "*=", "/=", "%=", "+", "-", "*", "/", "%", "<", ">", "=", "(", ")", "[", "]", "{",
    "}", ",", ":", ".",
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
    match rest {
        _ if rest.starts_with("&&") => instead("and", "&&"),
        _ if rest.starts_with("||") => instead("or", "||"),
        _ if rest.starts_with('!') && !rest.starts_with("!=") => instead("not", "!"),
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

    for (number, text) in source.lines().enumerate() {
        let line = before + number + 1;
        let body = text.trim_start_matches([' ', '\t']);
        if body.is_empty() || body.starts_with('#') {
            continue;
        }
        last_line = line;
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

        let col = words(body, line, lead.len() + 1, &mut open_brackets, &mut out)?;
        if open_brackets == 0 {
            out.push(Token { tok: Tok::Newline, line, col });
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

/// The words of one line, from `col` on. Gives back the column after the last one.
fn words(mut rest: &str, line: usize, mut col: usize, open: &mut usize, out: &mut Vec<Token>) -> Result<usize> {
    while let Some(c) = rest.chars().next() {
        if c == ' ' || c == '\t' {
            rest = &rest[1..];
            col += 1;
            continue;
        }
        if c == '#' {
            break;
        }
        if let Some((msg, short)) = foreign_sign(rest, out.last()) {
            return err(line, col, msg).short(short);
        }
        let used;
        let tok;
        if rest.starts_with("f\"") || rest.starts_with("f'") {
            (tok, used) = mixed_token(rest, line, col)?;
        } else if c.is_ascii_digit() {
            (tok, used) = number_token(rest, line, col)?;
        } else if c.is_alphabetic() || c == '_' {
            used = rest.find(|c: char| !(c.is_alphanumeric() || c == '_')).unwrap_or(rest.len());
            let word = &rest[..used];
            tok = match KEYWORDS.iter().find(|k| **k == word) {
                Some(k) => Tok::Sym(k),
                None => Tok::Name(word.to_string()),
            };
        } else if c == '"' || c == '\'' {
            (tok, used) = text_token(rest, line, col)?;
        } else if let Some(p) = PUNCT.iter().find(|p| rest.starts_with(**p)) {
            used = p.len();
            tok = Tok::Sym(p);
            match *p {
                "(" | "[" | "{" => *open += 1,
                ")" | "]" | "}" => *open = open.saturating_sub(1),
                _ => {}
            }
        } else {
            return err(line, col, format!("\"{c}\" means nothing here"));
        }
        out.push(Token { tok, line, col });
        col += rest[..used].chars().count();
        rest = &rest[used..];
    }
    Ok(col)
}

/// f"Hello {name}". Returns it with the number of bytes read.
fn mixed_token(rest: &str, line: usize, col: usize) -> Result<(Tok, usize)> {
    if rest[1..].starts_with("\"\"\"") || rest[1..].starts_with("'''") {
        return err(line, col, "put one quote on each side of text; for more lines, use \"\\n\"").short("no triple quotes; use one");
    }
    let quote = rest[1..].chars().next().unwrap();
    let mut pieces = Vec::new();
    let mut text = String::new();
    let mut at = 2;
    while let Some(c) = rest[at..].chars().next() {
        let after = &rest[at + c.len_utf8()..];
        let here = col + rest[..at].chars().count();
        match c {
            _ if c == quote => {
                pieces.push(Piece::Text(text));
                return Ok((Tok::Mixed(pieces), at + 1));
            }
            '\\' => {
                let Some(next) = after.chars().next() else { break };
                text.push(escaped(next, line, here)?);
                at += 1 + next.len_utf8();
            }
            '{' | '}' if after.starts_with(c) => {
                text.push(c);
                at += 2;
            }
            '}' => return err(line, here, "this \"}\" has no \"{\"; to show a \"}\", write \"}}\"").short("} -> }}"),
            '{' => {
                let (code, look, size) = inside(after, line, here)?;
                let mut tokens = Vec::new();
                words(code, line, here + 1, &mut 0, &mut tokens)?;
                if tokens.is_empty() {
                    return err(line, here, "put a value between \"{\" and \"}\"; to show a \"{\", write \"{{\"").short("empty {}");
                }
                tokens.push(Token { tok: Tok::End, line, col: here + 1 + code.chars().count() });
                pieces.push(Piece::Text(std::mem::take(&mut text)));
                pieces.push(Piece::Code(tokens, look.map(str::to_string)));
                at += 1 + size;
            }
            _ => {
                text.push(c);
                at += c.len_utf8();
            }
        }
    }
    err(line, col, "this text is missing its closing quote").short("missing closing quote")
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

/// The letter that a backslash and this one stand for.
fn escaped(c: char, line: usize, col: usize) -> Result<char> {
    match c {
        'n' => Ok('\n'),
        't' => Ok('\t'),
        '\\' | '"' | '\'' => Ok(c),
        _ => err(line, col, format!("\"\\{c}\" means nothing inside text")),
    }
}

/// Text in quotes. Returns it with the number of bytes read, quotes included.
fn text_token(rest: &str, line: usize, col: usize) -> Result<(Tok, usize)> {
    let mut chars = rest.char_indices();
    let quote = chars.next().unwrap().1;
    if rest.starts_with("\"\"\"") || rest.starts_with("\'\'\'") {
        return err(line, col, "put one quote on each side of text; for more lines, use \"\\n\" or put each line in its own quotes")
            .short("no triple quotes; use one");
    }
    let mut text = String::new();
    while let Some((at, c)) = chars.next() {
        if c == quote {
            return Ok((Tok::Str(text), at + 1));
        }
        if c != '\\' {
            text.push(c);
            continue;
        }
        match chars.next() {
            Some((_, c)) => text.push(escaped(c, line, col)?),
            None => break,
        }
    }
    err(line, col, "this text is missing its closing quote").short("missing closing quote")
}

fn number_token(rest: &str, line: usize, col: usize) -> Result<(Tok, usize)> {
    let digits = |s: &str| s.find(|c: char| !(c.is_ascii_digit() || c == '_')).unwrap_or(s.len());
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
