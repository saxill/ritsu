use crate::error::{Result, Short, err};

#[derive(Debug, Clone, PartialEq)]
pub enum Tok {
    Int(i64),
    Float(f64),
    Str(String),
    Name(String),
    /// Keywords and punctuation, kept as their own text.
    Sym(&'static str),
    Newline,
    Indent,
    Dedent,
    End,
}

#[derive(Debug, Clone)]
pub struct Token {
    pub tok: Tok,
    pub line: usize,
    pub col: usize,
}

const KEYWORDS: &[&str] = &[
    "func", "def", "if", "elif", "else", "while", "break", "continue", "return", "True", "False", "and", "or", "not", "is",
    "for", "in",
];

// Longest first, so that "->" is not read as "-" then ">".
const PUNCT: &[&str] = &[
    "->", "//", "==", "!=", "<=", ">=", "+=", "-=", "*=", "+", "-", "*", "/", "%", "<", ">", "=", "(", ")", "[", "]", ",", ":", ".",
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
        _ if rest.starts_with('{') => {
            let msg = "dictionaries are not supported yet; use a group, like (name = \"a\", size = 1)";
            Some((msg.into(), "no dictionaries; use (name = \"a\", size = 1)".into()))
        }
        _ if rest.starts_with("f\"") || rest.starts_with("f'") => {
            let msg = "values can't be put inside text yet; join them, like \"n is \" + (n -> str)";
            Some((msg.into(), "no f-text; join: \"n is \" + (n -> str)".into()))
        }
        _ => None,
    }
}

pub fn lex(source: &str) -> Result<Vec<Token>> {
    let mut out: Vec<Token> = Vec::new();
    let mut indents = vec![0usize];
    let mut open_brackets = 0usize;
    let mut last_line = 1;

    for (number, text) in source.lines().enumerate() {
        let line = number + 1;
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

        let mut col = lead.len() + 1;
        let mut rest = body;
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
            if c.is_ascii_digit() {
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
                    "(" | "[" => open_brackets += 1,
                    ")" | "]" => open_brackets = open_brackets.saturating_sub(1),
                    _ => {}
                }
            } else {
                return err(line, col, format!("\"{c}\" means nothing here"));
            }
            out.push(Token { tok, line, col });
            col += rest[..used].chars().count();
            rest = &rest[used..];
        }
        if open_brackets == 0 {
            out.push(Token { tok: Tok::Newline, line, col });
        }
    }
    if open_brackets > 0 {
        return err(last_line, 1, "a \"(\" or \"[\" was never closed");
    }
    for _ in 1..indents.len() {
        out.push(Token { tok: Tok::Dedent, line: last_line, col: 1 });
    }
    out.push(Token { tok: Tok::End, line: last_line, col: 1 });
    Ok(out)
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
            Some((_, 'n')) => text.push('\n'),
            Some((_, 't')) => text.push('\t'),
            Some((_, c @ ('\\' | '"' | '\''))) => text.push(c),
            Some((_, c)) => return err(line, col, format!("\"\\{c}\" means nothing inside text")),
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
