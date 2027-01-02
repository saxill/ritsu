//! Functions that AI models use: how a model is told about them, and how they
//! are run with the inputs that a model gives.

use crate::guard::{self, Run};
use crate::json::{self, Json, write_text};
use crate::values::{Kind, Str, free, free_str, text};

/// A model and what it can use. The compiler makes these; they must match
/// `agent` in src/codegen.rs. "serve" is one too, without a model, and so are
/// all pages together.
#[repr(C)]
pub struct Agent {
    name: *const Str,
    about: *const Str,
    model: *const Str,
    /// What an answer has to be, or null for text.
    answer: *const Kind,
    count: usize,
    /// How many times it may use tools for one question; 0 is the usual.
    pub rounds: usize,
    /// How many tokens one question may take; 0 is no limit.
    pub tokens: usize,
    // The tools follow.
}

#[repr(C)]
pub struct Tool {
    name: *const Str,
    about: *const Str,
    /// A group with everything the tool needs.
    input: *const Kind,
    run: Run,
}

impl Agent {
    pub fn name(&self) -> &str {
        unsafe { text(self.name) }
    }

    pub fn about(&self) -> &str {
        unsafe { text(self.about) }
    }

    pub fn model(&self) -> &str {
        unsafe { text(self.model) }
    }

    pub fn answer(&self) -> Option<&Kind> {
        unsafe { self.answer.as_ref() }
    }

    pub fn tools(&self) -> &[Tool] {
        unsafe { std::slice::from_raw_parts((&raw const *self).add(1).cast(), self.count) }
    }

    pub fn tool(&self, name: &str) -> Option<&Tool> {
        self.tools().iter().find(|tool| unsafe { text(tool.name) } == name)
    }

    /// The JSON that tells a model about the tools. Claude and MCP each have
    /// their own word for the inputs.
    pub fn describe_tools(&self, inputs: &str, out: &mut String) {
        out.push('[');
        for (i, tool) in self.tools().iter().enumerate() {
            out.push_str(if i > 0 { ", {\"name\": " } else { "{\"name\": " });
            write_text(unsafe { text(tool.name) }, out);
            out.push_str(", \"description\": ");
            write_text(unsafe { text(tool.about) }, out);
            out.push_str(&format!(", \"{inputs}\": "));
            describe(unsafe { &*tool.input }, false, out);
            out.push('}');
        }
        out.push(']');
    }
}

impl Tool {
    pub fn name(&self) -> &str {
        unsafe { text(self.name) }
    }

    pub fn about(&self) -> &str {
        unsafe { text(self.about) }
    }

    pub fn input(&self) -> &Kind {
        unsafe { &*self.input }
    }

    pub fn run(&self) -> Run {
        self.run
    }

    /// Use the tool. Gives back what it says, or why it could not be done.
    pub fn use_with(&self, input: Json) -> Result<String, String> {
        unsafe {
            let kind = &*self.input;
            let group = json::read(input.source(), kind).map_err(|why| format!("the inputs are wrong: {why}"))?;
            // The tool only looks at the group, so it is still whole after a failure.
            let said = guard::run(self.run, group as *const u64, guard::Way::Tool).map(|made| {
                let said = text(made).to_string();
                free_str(made);
                said
            });
            free(group, kind);
            said.map_err(|failure| failure.what)
        }
    }
}

/// Describe a kind of value the way AI models know it (JSON Schema). `whole`
/// asks for every field, also those that could be left out.
pub fn describe(kind: &Kind, whole: bool, out: &mut String) {
    match kind.tag {
        0 => out.push_str("{\"type\": \"integer\"}"),
        1 => out.push_str("{\"type\": \"number\"}"),
        2 => out.push_str("{\"type\": \"boolean\"}"),
        3 => out.push_str("{\"type\": \"string\"}"),
        4 => {
            out.push_str("{\"type\": \"array\", \"items\": ");
            describe(unsafe { kind.item() }, whole, out);
            out.push('}');
        }
        6 => {
            out.push_str("{\"type\": \"object\", \"additionalProperties\": ");
            describe(unsafe { kind.item() }, whole, out);
            out.push('}');
        }
        _ => {
            let field = |i: usize| unsafe {
                let (name, of) = kind.field(i);
                (name, of, whole || kind.default(i).is_none())
            };
            let fields: Vec<(&str, &Kind, bool)> = (0..kind.fields).map(field).collect();
            describe_group(&fields, whole, out);
        }
    }
}

/// The fields of a group: name, kind, and whether it has to be there.
pub fn describe_group(fields: &[(&str, &Kind, bool)], whole: bool, out: &mut String) {
    let comma = |i: usize| if i > 0 { ", " } else { "" };
    out.push_str("{\"type\": \"object\", \"properties\": {");
    for (i, (name, kind, _)) in fields.iter().enumerate() {
        out.push_str(comma(i));
        write_text(name, out);
        out.push_str(": ");
        describe(kind, whole, out);
    }
    out.push('}');
    if fields.iter().any(|(.., needed)| *needed) {
        out.push_str(", \"required\": [");
        for (i, (name, ..)) in fields.iter().filter(|(.., needed)| *needed).enumerate() {
            out.push_str(comma(i));
            write_text(name, out);
        }
        out.push(']');
    }
    out.push_str(", \"additionalProperties\": false}");
}
