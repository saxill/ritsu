/// A mistake in the user's program, pointing at the place it was found.
#[derive(Debug)]
pub struct Error {
    pub line: usize,
    pub col: usize,
    pub msg: String,
}

pub type Result<T> = std::result::Result<T, Error>;

pub fn err<T>(line: usize, col: usize, msg: impl Into<String>) -> Result<T> {
    Err(Error { line, col, msg: msg.into() })
}

impl Error {
    /// The message, then the line it happened on with a mark under the spot.
    pub fn render(&self, source: &str) -> String {
        let text = source.lines().nth(self.line.saturating_sub(1)).unwrap_or("");
        let gap = " ".repeat(self.col.saturating_sub(1));
        format!("line {}: {}\n  {text}\n  {gap}^", self.line, self.msg)
    }
}
