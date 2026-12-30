//! Mistakes in the user's program, and how they are shown.

use crate::files::Files;

/// A mistake, or something that looks like one, and the place it was found.
#[derive(Debug, Clone)]
pub struct Error {
    pub line: usize,
    pub col: usize,
    pub msg: String,
    /// The same thing in as few words as possible, for AI agents, which pay
    /// for every word they read.
    pub short: Option<String>,
}

pub type Result<T> = std::result::Result<T, Error>;

pub fn err<T>(line: usize, col: usize, msg: impl Into<String>) -> Result<T> {
    Err(Error { line, col, msg: msg.into(), short: None })
}

/// Something went wrong only because of a mistake that is already reported.
pub fn already_reported<T>() -> Result<T> {
    err(0, 0, "")
}

pub trait Short {
    /// Add the version for agents.
    fn short(self, text: impl Into<String>) -> Self;
}

impl<T> Short for Result<T> {
    fn short(self, text: impl Into<String>) -> Self {
        self.map_err(|e| Error { short: Some(text.into()), ..e })
    }
}

impl Error {
    pub fn is_new(&self) -> bool {
        !self.msg.is_empty()
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Reader {
    Person,
    Agent,
}

/// More than this many at once is no help to anyone.
const MOST: usize = 10;

/// Everything found in one program. `what` goes in front: "" or "warning".
pub fn show(found: &[Error], what: &str, files: &Files, reader: Reader) -> String {
    let mut parts: Vec<String> = found
        .iter()
        .take(MOST)
        .map(|e| {
            let (file, line, text) = files.line(e.line);
            let sep = |sign: &str| if what.is_empty() { "" } else { sign }.to_string();
            match reader {
                Reader::Agent => {
                    let file = file.map_or(String::new(), |file| file + ":");
                    let msg = files.as_written(e.line, e.short.as_ref().unwrap_or(&e.msg));
                    format!("{what}{}{file}{line}:{} {msg}", sep(" "), e.col)
                }
                Reader::Person => {
                    let file = file.map_or(String::new(), |file| file + ", ");
                    let msg = files.as_written(e.line, &e.msg);
                    let gap = " ".repeat(e.col.saturating_sub(1));
                    let mark = "^".repeat(width(text, e.col));
                    format!("{what}{}{file}line {line}: {msg}\n  {text}\n  {gap}{mark}", sep(", "))
                }
            }
        })
        .collect();
    if found.len() > MOST {
        parts.push(format!("... and {} more", found.len() - MOST));
    }
    parts.join(if reader == Reader::Agent { "\n" } else { "\n\n" })
}

/// How many letters the word, number, text or sign at this column has.
fn width(text: &str, col: usize) -> usize {
    let rest: Vec<char> = text.chars().skip(col.saturating_sub(1)).collect();
    let is_word = |c: &char| c.is_alphanumeric() || *c == '_';
    let found = match rest.first() {
        Some(c) if is_word(c) => rest.iter().take_while(|c| is_word(c)).count(),
        Some(quote @ ('"' | '\'')) if rest.iter().take(3).filter(|c| *c == quote).count() == 3 => 3,
        Some(quote @ ('"' | '\'')) => rest.iter().skip(1).position(|c| c == quote).map_or(rest.len(), |end| end + 2),
        Some(_) => {
            let sign = |length: &usize| crate::lexer::is_sign(&rest.iter().take(*length).collect::<String>());
            [3, 2].into_iter().find(sign).unwrap_or(1)
        }
        None => 1,
    };
    found.max(1)
}

/// The name that was probably meant, if one is close enough. For things from
/// another file, like helpers.size, "size" is close too.
pub fn closest<'a>(wrong: &str, names: impl IntoIterator<Item = &'a str>) -> Option<&'a str> {
    let length = wrong.chars().count();
    let last = |name: &'a str| name.rsplit('.').next().unwrap_or(name);
    let far = |name: &str| distance(&wrong.to_lowercase(), &name.to_lowercase());
    let most = if length < 3 { 0 } else { (length / 3).max(1) };
    names
        .into_iter()
        .map(|name| (far(name).min(far(last(name))), name))
        .filter(|(far, name)| *far <= most && *name != wrong)
        .min()
        .map(|(_, name)| name)
}

/// How many letters have to be added, dropped, changed or swapped.
fn distance(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let mut rows = vec![vec![0; b.len() + 1]; a.len() + 1];
    for (i, row) in rows.iter_mut().enumerate() {
        row[0] = i;
    }
    for j in 0..=b.len() {
        rows[0][j] = j;
    }
    for i in 1..=a.len() {
        for j in 1..=b.len() {
            let changed = rows[i - 1][j - 1] + usize::from(a[i - 1] != b[j - 1]);
            let mut best = changed.min(rows[i - 1][j] + 1).min(rows[i][j - 1] + 1);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                best = best.min(rows[i - 2][j - 2] + 1);
            }
            rows[i][j] = best;
        }
    }
    rows[a.len()][b.len()]
}
