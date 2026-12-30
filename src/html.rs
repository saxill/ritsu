//! h"<p>{name}</p>": what may stand at each place of a web page. A value is
//! written so that a browser shows it and never acts on it. Where that can't be
//! done, as inside <script>, only numbers are allowed.

/// What a value has to be made into.
#[derive(Debug, Clone, PartialEq)]
pub enum Place {
    /// Between tags, where other pieces of a page can go too.
    Open,
    /// In quotes, or in a comment.
    Quoted,
    /// The start of a link, which must not be a "javascript:" one.
    Link,
    /// Only a number or a fixed text is safe here. Says why, and what to do.
    Number(String),
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum State {
    Text,
    /// After "<".
    Open,
    /// <!doctype html> and the like.
    Mark,
    Comment,
    /// Inside a tag, where the name of a setting can start.
    Tag,
    Name,
    /// After the name of a setting.
    Named,
    /// After "=".
    Value,
    Quoted(char),
    /// A value without quotes.
    Bare,
    /// Inside <script> or <style>.
    Raw,
}

/// Goes through a page, letter by letter.
pub struct Reader {
    state: State,
    tag: String,
    name: String,
    /// What is in the quotes so far, without spaces, up to where it is known
    /// what kind of link this is.
    link: String,
    /// The last letters, to find the end of a comment or a script.
    recent: String,
}

const LINKS: [&str; 9] = ["href", "src", "action", "formaction", "poster", "data", "cite", "background", "xlink:href"];

impl Reader {
    pub fn new() -> Reader {
        Reader { state: State::Text, tag: String::new(), name: String::new(), link: String::new(), recent: String::new() }
    }

    pub fn text(&mut self, text: &str) {
        text.chars().for_each(|c| self.letter(c));
    }

    fn letter(&mut self, c: char) {
        let space = c.is_ascii_whitespace();
        self.state = match self.state {
            State::Text if c == '<' => {
                self.tag.clear();
                State::Open
            }
            State::Text => State::Text,
            State::Open => match c {
                '!' | '?' if self.tag.is_empty() => {
                    self.recent.clear();
                    State::Mark
                }
                '/' if self.tag.is_empty() => {
                    self.tag.push('/');
                    State::Open
                }
                '>' => self.end(),
                '<' if self.tag.is_empty() => State::Open,
                _ if self.tag.is_empty() && !c.is_ascii_alphabetic() => State::Text,
                _ if space || c == '/' => State::Tag,
                _ => {
                    self.tag.push(c.to_ascii_lowercase());
                    State::Open
                }
            },
            State::Mark => {
                self.recent.push(c);
                match c {
                    // What was read counts for the end too: <!--> is a whole comment.
                    _ if self.recent == "--" => State::Comment,
                    '>' => State::Text,
                    _ => State::Mark,
                }
            }
            State::Comment => {
                self.remember(c);
                if self.recent.ends_with("-->") || self.recent.ends_with("--!>") { State::Text } else { State::Comment }
            }
            State::Raw => {
                self.remember(c);
                if self.recent.ends_with(&format!("</{}", self.tag)) {
                    self.tag.insert(0, '/');
                    State::Tag
                } else {
                    State::Raw
                }
            }
            State::Tag | State::Named if c == '>' => self.end(),
            State::Named if c == '=' => State::Value,
            State::Tag | State::Named if space => self.state,
            State::Tag | State::Named if c == '/' => State::Tag,
            State::Tag | State::Named => {
                self.name = c.to_ascii_lowercase().to_string();
                State::Name
            }
            State::Name => match c {
                '=' => State::Value,
                '>' => self.end(),
                '/' => State::Tag,
                _ if space => State::Named,
                _ => {
                    self.name.push(c.to_ascii_lowercase());
                    State::Name
                }
            },
            State::Value => match c {
                '"' | '\'' => {
                    self.link.clear();
                    State::Quoted(c)
                }
                '>' => self.end(),
                _ if space => State::Value,
                _ => State::Bare,
            },
            State::Quoted(quote) if c == quote => State::Tag,
            State::Quoted(_) => {
                if !space && !self.link.contains([':', '/', '?', '#']) {
                    self.link.push(c.to_ascii_lowercase());
                }
                self.state
            }
            State::Bare => match c {
                '>' => self.end(),
                _ if space => State::Tag,
                _ => State::Bare,
            },
        };
    }

    fn remember(&mut self, c: char) {
        self.recent.push(c.to_ascii_lowercase());
        if self.recent.len() > 40 {
            let from = (self.recent.len() - 20..).find(|at| self.recent.is_char_boundary(*at)).unwrap_or(0);
            self.recent.drain(..from);
        }
    }

    /// The ">" of a tag.
    fn end(&mut self) -> State {
        self.recent.clear();
        if matches!(self.tag.as_str(), "script" | "style") { State::Raw } else { State::Text }
    }

    /// Where a value would go that is put here.
    pub fn place(&self) -> Place {
        let runs = |what: &str| {
            Place::Number(format!("a browser runs what is in {what}; put the value in a setting like data-name=\"{{...}}\" and read it from there"))
        };
        match self.state {
            State::Text => Place::Open,
            State::Comment => Place::Quoted,
            State::Quoted(_) => match self.name.as_str() {
                name if name.starts_with("on") => runs(name),
                "style" | "srcdoc" | "srcset" => Place::Number(format!("a text can do harm in {}=\"...\"", self.name)),
                name if LINKS.contains(&name) => match self.link.split_once(':') {
                    Some(("http" | "https" | "mailto" | "tel", _)) => Place::Quoted,
                    Some((kind, _)) => runs(&format!("a \"{kind}:\" link")),
                    None if self.link.contains(['/', '?', '#']) => Place::Quoted,
                    None => Place::Link,
                },
                _ => Place::Quoted,
            },
            State::Value | State::Bare => Place::Number(format!("put quotes around it, like {}=\"{{...}}\"", self.name)),
            State::Raw if self.tag == "style" => Place::Number("a text can do harm inside <style>".into()),
            State::Raw => runs("<script>"),
            State::Open | State::Mark | State::Tag | State::Name | State::Named => {
                Place::Number("inside a tag there can only be a fixed text, like {\"checked\" if done else \"\"}".into())
            }
        }
    }

    /// Go on after a value.
    pub fn value(&mut self) {
        match self.state {
            State::Value => self.state = State::Bare,
            State::Mark | State::Comment | State::Raw => self.remember('.'),
            _ => {}
        }
    }

    /// What was not finished, if anything.
    pub fn unfinished(&self) -> Option<String> {
        match self.state {
            State::Text => None,
            State::Raw => Some(format!("<{}> is not closed", self.tag)),
            State::Comment => Some("\"<!--\" is not closed".into()),
            State::Open if self.tag.is_empty() => Some("write &lt; for a \"<\" at the end".into()),
            State::Quoted(quote) => Some(format!("{}= is missing its closing {quote}", self.name)),
            State::Mark => Some("\"<!\" is missing its \">\"".into()),
            _ => Some(format!("<{} is missing its \">\"", self.tag)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The place of the "{}" in a page.
    fn place(page: &str) -> Place {
        let (before, after) = page.split_once("{}").unwrap();
        let mut reader = Reader::new();
        reader.text(before);
        let place = reader.place();
        reader.value();
        reader.text(after);
        assert_eq!(reader.unfinished(), None, "{page}");
        place
    }

    #[test]
    fn where_a_text_is_safe() {
        for page in [
            "{}",
            "<p>{}</p>",
            "1 < 2 {}",
            "a << {}",
            "<br/>{}",
            "<textarea>{}</textarea>",
            "<!-- <script> -->{}",
            "<!-->{}",
            "<!--->{}",
            "<!-- a --!>{}",
            "<script>if (a < b) {'</p>'}</script>{}",
            "<STYLE>p { color: red }</style >{}",
            "<!doctype html>{}",
            "<script src=\"/a.js\"></script>{}",
        ] {
            assert_eq!(place(page), Place::Open, "{page}");
        }
        for page in [
            "<p title=\"a > b {}\">",
            "<p title='{}'>",
            "<p title = \"javascript:{}\">",
            "<a href=\"/users/{}\">",
            "<a href=\"users?id={}\">",
            "<a href=\"https://example.com/{}\">",
            "<a href=\"mailto:{}\">",
            "<!-- {} -->",
            "<input value = \"{}\">",
        ] {
            assert_eq!(place(page), Place::Quoted, "{page}");
        }
        for page in ["<a href=\"{}\">", "<img src=' {}'>", "<form method=\"post\" ACTION=\"{}\">", "<a href=\"java{}\">"] {
            assert_eq!(place(page), Place::Link, "{page}");
        }
        for page in [
            "<script>{}</script>",
            "<script>let a = \"{}\"</script>",
            "<style>p { color: {} }</style>",
            "<p onclick=\"go('{}')\">",
            "<a href=\" JavaScript:go('{}')\">",
            "<a href=\"java\nscript:go('{}')\">",
            "<p style=\"color: {}\">",
            "<p class={}>",
            "<p class=a{}>",
            "<p {}>",
            "<h{}>",
            "<{}>",
            "<p {}=\"x\">",
            "<!doctype {}>",
        ] {
            assert!(matches!(place(page), Place::Number(_)), "{page}");
        }
    }

    #[test]
    fn a_link_made_of_several_values() {
        let mut reader = Reader::new();
        reader.text("<a href=\"");
        reader.value();
        assert_eq!(reader.place(), Place::Link, "\"java\" and then \"script:\"");
        reader.text("/");
        assert_eq!(reader.place(), Place::Quoted);
    }

    #[test]
    fn what_is_not_finished() {
        let unfinished = |page: &str| {
            let mut reader = Reader::new();
            reader.text(page);
            reader.unfinished()
        };
        for page in ["", "a < b", "<p>", "<script></script>", "<!-- a -->"] {
            assert_eq!(unfinished(page), None, "{page}");
        }
        for page in ["<p", "a <", "<p class=\"a", "<script>", "<!-- a", "<p class", "<style>p {}", "<!doctype"] {
            assert!(unfinished(page).is_some(), "{page}");
        }
    }
}
