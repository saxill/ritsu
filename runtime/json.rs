//! JSON: straight from a value to text, and straight from text to a value of a
//! known type.

use std::fmt::Write;

use crate::dict::{Dict, key_kind, rt_dict_new, rt_dict_place};
use crate::or_fail;
use crate::values::{Kind, Str, free, free_record, items, list_of, new_text, rt_record_new, text};

/// Deeper than any sensible data, and shallow enough to never fill the stack.
const DEEPEST: usize = 500;

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_json_write(word: u64, kind: &Kind, line: i64) -> *mut Str {
    let mut out = String::new();
    let done = unsafe { write(word, kind, &mut out) }.map(|()| out);
    new_text(&or_fail(done, line))
}

unsafe fn write(word: u64, kind: &Kind, out: &mut String) -> Result<()> {
    unsafe {
        match kind.tag {
            0 => {
                let _ = write!(out, "{}", word as i64);
            }
            1 => {
                let value = f64::from_bits(word);
                if !value.is_finite() {
                    return Err(format!("{value:?} can't be written as JSON"));
                }
                let _ = write!(out, "{value:?}");
            }
            2 => out.push_str(if word != 0 { "true" } else { "false" }),
            3 => write_text(text(word as *const Str), out),
            4 => {
                out.push('[');
                for (i, item) in items(word as *const _).iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    write(*item, kind.item(), out)?;
                }
                out.push(']');
            }
            6 => {
                out.push('{');
                for (i, entry) in (*(word as *const Dict)).entries().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    match key_kind(kind).tag {
                        3 => write_text(text(entry.key as *const Str), out),
                        _ => write_text(&(entry.key as i64).to_string(), out),
                    }
                    out.push_str(": ");
                    write(entry.value, kind.item(), out)?;
                }
                out.push('}');
            }
            _ => {
                out.push('{');
                for i in 0..kind.fields {
                    let (name, field) = kind.field(i);
                    if i > 0 {
                        out.push_str(", ");
                    }
                    write_text(name, out);
                    out.push_str(": ");
                    write(*(word as *const u64).add(i), field, out)?;
                }
                out.push('}');
            }
        }
    }
    Ok(())
}

pub fn write_text(text: &str, out: &mut String) {
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c < ' ' => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_json_read(from: *const Str, kind: &Kind, line: i64) -> u64 {
    or_fail(unsafe { read(text(from), kind) }, line)
}

/// Make a value of this kind. If it can't be done, says why.
pub unsafe fn read(text: &str, kind: &Kind) -> Result<u64> {
    let mut reader = Reader::new(text);
    reader.space();
    if !matches!(reader.peek(), Some(b'{' | b'[' | b'"' | b'-' | b'0'..=b'9' | b't' | b'f' | b'n')) {
        let start: String = text.trim().chars().take(60).collect();
        return Err(if start.is_empty() { "this is not JSON; it is empty".into() } else { format!("this is not JSON; it starts with {start:?}") });
    }
    let word = unsafe { reader.value(kind)? };
    if let Err(why) = reader.end() {
        unsafe { free(word, kind) };
        return Err(why);
    }
    Ok(word)
}

/// JSON that was looked through and has no mistakes, for when it is not known
/// beforehand what is in it. Its parts are found when they are asked for.
#[derive(Clone, Copy)]
pub struct Json<'a>(&'a str);

impl<'a> Json<'a> {
    pub fn new(text: &'a str) -> Result<Json<'a>> {
        let mut reader = Reader::new(text);
        let whole = reader.piece()?;
        reader.end()?;
        Ok(whole)
    }

    /// Exactly as it was written.
    pub fn source(self) -> &'a str {
        self.0
    }

    pub fn is_group(self) -> bool {
        self.0.starts_with('{')
    }

    /// A value in a group. The last one counts, as in `Reader::group`.
    pub fn get(self, wanted: &str) -> Option<Json<'a>> {
        let mut found = None;
        if self.is_group() {
            let _ = Reader::new(self.0).fields(|reader, name| {
                let piece = reader.piece()?;
                if name == wanted {
                    found = Some(piece);
                }
                Ok(())
            });
        }
        found
    }

    /// What a list holds; nothing if this is not a list.
    pub fn items(self) -> Vec<Json<'a>> {
        let mut found = Vec::new();
        if self.0.starts_with('[') {
            let _ = Reader::new(self.0).list(|reader| {
                found.push(reader.piece()?);
                Ok(())
            });
        }
        found
    }

    pub fn int(self) -> Option<i64> {
        self.0.parse().ok()
    }

    pub fn text(self) -> Option<String> {
        self.0.starts_with('"').then(|| Reader::new(self.0).string().ok()).flatten()
    }
}

/// What was read, or why it could not be.
type Result<T> = std::result::Result<T, String>;

enum Step {
    Field(String),
    Item(usize),
}

struct Reader<'a> {
    text: &'a str,
    at: usize,
    /// Where in the data we are, for messages.
    path: Vec<Step>,
}

impl<'a> Reader<'a> {
    fn new(text: &'a str) -> Reader<'a> {
        Reader { text, at: 0, path: Vec::new() }
    }

    fn peek(&self) -> Option<u8> {
        self.text.as_bytes().get(self.at).copied()
    }

    fn space(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\n' | b'\r' | b'\t')) {
            self.at += 1;
        }
    }

    fn eat(&mut self, byte: u8) -> bool {
        self.space();
        let found = self.peek() == Some(byte);
        self.at += usize::from(found);
        found
    }

    fn end(&mut self) -> Result<()> {
        self.space();
        if self.at < self.text.len() { self.broken("nothing more") } else { Ok(()) }
    }

    /// Any value, as it is written.
    fn piece(&mut self) -> Result<Json<'a>> {
        self.space();
        let start = self.at;
        self.skip(0)?;
        Ok(Json(&self.text[start..self.at]))
    }

    fn broken<T>(&self, expected: &str) -> Result<T> {
        let letter = String::from_utf8_lossy(&self.text.as_bytes()[..self.at]).chars().count() + 1;
        Err(format!("this JSON is broken at letter {letter}: expected {expected}"))
    }

    fn place(&self) -> String {
        let mut out = String::new();
        for step in &self.path {
            let _ = match step {
                Step::Field(name) if out.is_empty() => write!(out, "{name}"),
                Step::Field(name) => write!(out, ".{name}"),
                Step::Item(index) => write!(out, "[{index}]"),
            };
        }
        out
    }

    /// The value here is not of the wanted kind.
    fn wrong<T>(&self, kind: &Kind) -> Result<T> {
        let want = ["an int", "a float", "a bool", "a str", "a list", "a group", "a dict"][kind.tag as usize];
        let rest = &self.text[self.at..];
        let got = match self.peek() {
            Some(b'"') => "text",
            Some(b'{') => "a group",
            Some(b'[') => "a list",
            _ => rest.split([',', ']', '}', ' ', '\n', '\r', '\t']).next().unwrap_or(""),
        };
        let known = matches!(self.peek(), Some(b'"' | b'{' | b'[' | b'-' | b'0'..=b'9')) || matches!(got, "true" | "false" | "null");
        if !known {
            return self.broken("a value");
        }
        let place = self.place();
        let start = if place.is_empty() { "the JSON".to_string() } else { format!("in the JSON, {place}") };
        Err(format!("{start} is {got}, not {want}"))
    }

    fn check_depth(&self, depth: usize) -> Result<()> {
        if depth > DEEPEST { Err("this JSON has too many things inside each other".into()) } else { Ok(()) }
    }

    unsafe fn value(&mut self, kind: &Kind) -> Result<u64> {
        self.space();
        self.check_depth(self.path.len())?;
        Ok(match (kind.tag, self.peek()) {
            (0, Some(b'-' | b'0'..=b'9')) => {
                let start = self.at;
                let number = self.number()?;
                if let Ok(whole) = number.parse::<i64>() {
                    return Ok(whole as u64);
                }
                // 2.0 and 1e3 are whole numbers too.
                match number.parse::<f64>() {
                    Ok(value) if value == value.floor() && value.abs() < 9e15 => value as i64 as u64,
                    _ => {
                        self.at = start;
                        return self.wrong(kind);
                    }
                }
            }
            (1, Some(b'-' | b'0'..=b'9')) => {
                let start = self.at;
                match self.number()?.parse::<f64>() {
                    Ok(value) if value.is_finite() => value.to_bits(),
                    _ => {
                        self.at = start;
                        return self.wrong(kind);
                    }
                }
            }
            (2, Some(b't')) if self.word("true") => 1,
            (2, Some(b'f')) if self.word("false") => 0,
            (3, Some(b'"')) => new_text(&self.string()?) as u64,
            (4, Some(b'[')) => {
                let mut found = Vec::new();
                let read = self.list(|reader| {
                    reader.path.push(Step::Item(found.len()));
                    found.push(unsafe { reader.value(kind.item())? });
                    reader.path.pop();
                    Ok(())
                });
                if let Err(why) = read {
                    found.iter().for_each(|word| unsafe { free(*word, kind.item()) });
                    return Err(why);
                }
                list_of(found) as u64
            }
            (5, Some(b'{')) => unsafe { self.group(kind)? },
            (6, Some(b'{')) => unsafe { self.dict(kind)? },
            _ => return self.wrong(kind),
        })
    }

    /// Any names, each with a value of the same kind. The last one counts if a
    /// name is there twice.
    unsafe fn dict(&mut self, kind: &Kind) -> Result<u64> {
        let dict = rt_dict_new(0);
        let read = self.fields(|reader, name| unsafe {
            let key = match key_kind(kind).tag {
                3 => None,
                _ => match name.parse::<i64>() {
                    Ok(number) => Some(number as u64),
                    Err(_) => {
                        let place = reader.place();
                        let inside = if place.is_empty() { place } else { format!(" in {place}") };
                        return Err(format!("the JSON has the name {name:?}{inside}, which is not an int"));
                    }
                },
            };
            reader.path.push(Step::Field(name.clone()));
            let value = reader.value(kind.item())?;
            reader.path.pop();
            let key = key.unwrap_or_else(|| new_text(&name) as u64);
            let place = rt_dict_place(&mut *dict, key, kind, 1);
            if *place != 0 {
                free(*place, kind.item());
            }
            place.write(value);
            Ok(())
        });
        if let Err(why) = read {
            unsafe { free(dict as u64, kind) };
            return Err(why);
        }
        Ok(dict as u64)
    }

    unsafe fn group(&mut self, kind: &Kind) -> Result<u64> {
        let record = rt_record_new(kind.fields as i64);
        let mut seen = vec![false; kind.fields];
        let read = self.fields(|reader, name| unsafe {
            match (0..kind.fields).find(|i| kind.field(*i).0 == name) {
                Some(i) => {
                    let field = kind.field(i).1;
                    // Often written for something that is left out.
                    reader.space();
                    if kind.default(i).is_some() && reader.word("null") {
                        return Ok(());
                    }
                    reader.path.push(Step::Field(name));
                    let value = reader.value(field)?;
                    reader.path.pop();
                    if seen[i] {
                        free(*record.add(i), field);
                    }
                    record.add(i).write(value);
                    seen[i] = true;
                }
                None => reader.skip(0)?,
            }
            Ok(())
        });
        let read = read.and_then(|()| unsafe {
            for i in 0..kind.fields {
                if let (false, Some(default)) = (seen[i], kind.default(i)) {
                    record.add(i).write(crate::json::read(default, kind.field(i).1)?);
                    seen[i] = true;
                }
            }
            Ok(())
        });
        let whole = read.and_then(|()| match seen.iter().position(|s| !s) {
            Some(missing) => {
                let place = self.place();
                let inside = if place.is_empty() { place } else { format!(" in {place}") };
                Err(format!("the JSON has no {:?}{inside}", unsafe { kind.field(missing) }.0))
            }
            None => Ok(record as u64),
        });
        if whole.is_err() {
            unsafe {
                (0..kind.fields).filter(|i| seen[*i]).for_each(|i| free(*record.add(i), kind.field(i).1));
                free_record(record, kind.fields);
            }
        }
        whole
    }

    fn list(&mut self, mut each: impl FnMut(&mut Self) -> Result<()>) -> Result<()> {
        self.at += 1;
        if self.eat(b']') {
            return Ok(());
        }
        loop {
            each(self)?;
            if self.eat(b']') {
                return Ok(());
            }
            if !self.eat(b',') {
                return self.broken("\",\" or \"]\"");
            }
        }
    }

    fn fields(&mut self, mut each: impl FnMut(&mut Self, String) -> Result<()>) -> Result<()> {
        self.at += 1;
        if self.eat(b'}') {
            return Ok(());
        }
        loop {
            self.space();
            if self.peek() != Some(b'"') {
                return self.broken("a name in quotes");
            }
            let name = self.string()?;
            if !self.eat(b':') {
                return self.broken("\":\"");
            }
            each(self, name)?;
            if self.eat(b'}') {
                return Ok(());
            }
            if !self.eat(b',') {
                return self.broken("\",\" or \"}\"");
            }
        }
    }

    /// Read past a value that nobody asked for.
    fn skip(&mut self, depth: usize) -> Result<()> {
        self.space();
        self.check_depth(depth)?;
        match self.peek() {
            Some(b'{') => self.fields(|reader, _| reader.skip(depth + 1)),
            Some(b'[') => self.list(|reader| reader.skip(depth + 1)),
            Some(b'"') => self.string().map(|_| ()),
            Some(b'-' | b'0'..=b'9') => self.number().map(|_| ()),
            _ if self.word("true") || self.word("false") || self.word("null") => Ok(()),
            _ => self.broken("a value"),
        }
    }

    fn word(&mut self, word: &str) -> bool {
        let found = self.text.as_bytes()[self.at..].starts_with(word.as_bytes());
        self.at += if found { word.len() } else { 0 };
        found
    }

    fn digits(&mut self) -> bool {
        let start = self.at;
        while matches!(self.peek(), Some(b'0'..=b'9')) {
            self.at += 1;
        }
        self.at > start
    }

    /// The text of a number, which JSON is strict about: no 05, .5 or 5.
    fn number(&mut self) -> Result<&'a str> {
        let start = self.at;
        self.at += usize::from(self.peek() == Some(b'-'));
        let mut fine = if self.peek() == Some(b'0') {
            self.at += 1;
            true
        } else {
            self.digits()
        };
        if self.peek() == Some(b'.') {
            self.at += 1;
            fine &= self.digits();
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.at += 1;
            self.at += usize::from(matches!(self.peek(), Some(b'+' | b'-')));
            fine &= self.digits();
        }
        if !fine {
            self.at = start;
            return self.broken("a number");
        }
        Ok(&self.text[start..self.at])
    }

    fn string(&mut self) -> Result<String> {
        self.at += 1;
        let mut out = String::new();
        loop {
            // None of these is ever part of a longer letter. A new line, a tab
            // and the like have to be written with a backslash.
            let rest = &self.text[self.at..];
            let plain = rest.bytes().position(|b| matches!(b, b'"' | b'\\' | 0..b' ')).unwrap_or(rest.len());
            out.push_str(&rest[..plain]);
            self.at += plain;
            match self.peek() {
                Some(b'"') => {
                    self.at += 1;
                    return Ok(out);
                }
                Some(b'\\') => self.at += 1,
                _ => return self.broken("a closing quote"),
            }
            let escape = self.peek();
            self.at += 1;
            out.push(match escape {
                Some(b'n') => '\n',
                Some(b't') => '\t',
                Some(b'r') => '\r',
                Some(b'b') => '\u{8}',
                Some(b'f') => '\u{c}',
                Some(c @ (b'"' | b'\\' | b'/')) => c as char,
                Some(b'u') => self.unicode()?,
                _ => {
                    self.at -= 1;
                    return self.broken("a letter that can follow \"\\\"");
                }
            });
        }
    }

    /// The four digits after \u. Two such pairs can make one letter.
    fn unicode(&mut self) -> Result<char> {
        let first = self.hex()?;
        if (0xD800..0xDC00).contains(&first) && self.text.as_bytes()[self.at..].starts_with(b"\\u") {
            let back = self.at;
            self.at += 2;
            let second = self.hex()?;
            if (0xDC00..0xE000).contains(&second) {
                let both = 0x10000 + ((first - 0xD800) << 10) + (second - 0xDC00);
                return Ok(char::from_u32(both).unwrap_or(char::REPLACEMENT_CHARACTER));
            }
            self.at = back;
        }
        Ok(char::from_u32(first).unwrap_or(char::REPLACEMENT_CHARACTER))
    }

    fn hex(&mut self) -> Result<u32> {
        let digits = self.text.as_bytes().get(self.at..self.at + 4);
        let digits = digits.filter(|d| d.iter().all(u8::is_ascii_hexdigit)).and_then(|d| std::str::from_utf8(d).ok());
        let Some(value) = digits.and_then(|d| u32::from_str_radix(d, 16).ok()) else {
            return self.broken("four digits after \"\\u\"");
        };
        self.at += 4;
        Ok(value)
    }
}
