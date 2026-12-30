//! "serve": offering the program's tools to AI apps, over MCP (the Model
//! Context Protocol, https://modelcontextprotocol.io). The app starts the
//! program, writes one JSON message per line to its input, and reads one line
//! per answer from its output.

use std::env;
use std::fmt::Write as _;
use std::io::{self, BufRead, IsTerminal, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::json::{Json, write_text};
use crate::tools::Agent;

/// The version in which every message says everything that is needed.
const NEWEST: &str = "2026-07-28";
/// In these, an app says hello first.
const OLDER: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];
/// The tools never change while the program runs.
const KEEP: &str = "\"ttlMs\": 3600000, \"cacheScope\": \"public\"";

const BROKEN: i32 = -32700;
const NOT_A_REQUEST: i32 = -32600;
const UNKNOWN: i32 = -32601;
const WRONG: i32 = -32602;
const OTHER_VERSION: i32 = -32022;

static SERVING: AtomicBool = AtomicBool::new(false);

pub fn is_serving() -> bool {
    SERVING.load(Ordering::Relaxed)
}

/// Called first in a program that has a "serve" somewhere.
#[unsafe(no_mangle)]
pub extern "C" fn rt_serving() {
    SERVING.store(true, Ordering::Relaxed);
}

/// Answer an AI app until it hangs up.
#[unsafe(no_mangle)]
pub extern "C" fn rt_serve(tools: &Agent) -> i64 {
    let mut server = Server { tools, name: name(), greeted: false };
    let mut input = io::stdin().lock();
    if input.is_terminal() {
        server.explain();
    }
    let mut line = Vec::new();
    while matches!(input.read_until(b'\n', &mut line), Ok(1..)) {
        let message = String::from_utf8_lossy(&line);
        let message = message.trim_end();
        if !message.is_empty() {
            if let Some(mut answer) = server.answer(message) {
                answer.push('\n');
                let mut out = io::stdout().lock();
                if out.write_all(answer.as_bytes()).and_then(|()| out.flush()).is_err() {
                    break;
                }
            }
        }
        line.clear();
    }
    0
}

/// Where the program is, and how to start it. "ritsu run" makes a program
/// that is gone afterwards, so then the source counts.
fn place() -> (PathBuf, &'static str) {
    match env::var_os("RITSU_SOURCE").filter(|s| !s.is_empty()) {
        Some(source) => (PathBuf::from(source), "ritsu run "),
        None => (env::current_exe().unwrap_or_default(), ""),
    }
}

fn name() -> String {
    place().0.file_stem().map_or("ritsu".into(), |name| name.to_string_lossy().into_owned())
}

fn error(id: &str, code: i32, message: &str, more: &str) -> String {
    let mut out = format!("{{\"jsonrpc\": \"2.0\", \"id\": {id}, \"error\": {{\"code\": {code}, \"message\": ");
    write_text(message, &mut out);
    let _ = write!(out, "{more}}}}}");
    out
}

struct Server<'a> {
    tools: &'a Agent,
    name: String,
    /// An older app has said hello.
    greeted: bool,
}

impl Server<'_> {
    /// Someone started the program by hand.
    fn explain(&self) {
        let (path, before) = place();
        let path = std::path::absolute(&path).unwrap_or(path);
        crate::complain(&format!("{} offers its tools to AI apps, and is waiting for one to say something.", self.name));
        crate::complain("The app has to start it. In Claude Code, for example:");
        crate::complain(&format!("  claude mcp add {} -- {before}\"{}\"", self.name.replace(' ', "-"), path.display()));
        crate::complain("Press Ctrl+C to stop.");
    }

    fn info(&self) -> String {
        let mut out = String::from("{\"name\": ");
        write_text(&self.name, &mut out);
        out.push_str(", \"version\": \"1.0.0\"}");
        out
    }

    /// The answer to one message, if it needs one.
    fn answer(&mut self, message: &str) -> Option<String> {
        let message = match Json::new(message) {
            Ok(message) => message,
            Err(why) => return Some(error("null", BROKEN, &why, "")),
        };
        let given = message.get("id");
        let id = given.map(Json::source).filter(|id| id.starts_with('"') || id.parse::<i64>().is_ok());
        let Some(method) = message.get("method").and_then(Json::text) else {
            // The answer to a question, but nothing was asked.
            let is_answer = message.get("result").is_some() || message.get("error").is_some();
            return (!is_answer).then(|| error(id.unwrap_or("null"), NOT_A_REQUEST, "this is not a request", ""));
        };
        // Without an id it only tells us something.
        given?;
        let Some(id) = id else {
            return Some(error("null", NOT_A_REQUEST, "the id has to be text or a whole number", ""));
        };
        Some(match self.result(&method, message.get("params")) {
            Ok(result) => format!("{{\"jsonrpc\": \"2.0\", \"id\": {id}, \"result\": {{{result}}}}}"),
            Err((code, why, more)) => error(id, code, &why, &more),
        })
    }

    /// What goes inside the result, or a code, a message and other parts of an error.
    fn result(&mut self, method: &str, params: Option<Json>) -> Result<String, (i32, String, String)> {
        let wrong = |code: i32, why: String| Err((code, why, String::new()));
        let meta = |name: &str| params?.get("_meta")?.get(&format!("io.modelcontextprotocol/{name}"));
        let version = meta("protocolVersion").and_then(Json::text);
        let older = version.is_none();
        if older && method == "initialize" {
            self.greeted = true;
            let wanted = params.and_then(|p| p.get("protocolVersion")).and_then(Json::text).unwrap_or_default();
            let version = OLDER.into_iter().find(|v| *v == wanted).unwrap_or(OLDER[0]);
            return Ok(format!("\"protocolVersion\": \"{version}\", \"capabilities\": {{\"tools\": {{}}}}, \"serverInfo\": {}", self.info()));
        }
        if older && method == "ping" {
            return Ok(String::new());
        }
        if !older || !self.greeted {
            let Some(version) = version.filter(|_| meta("clientCapabilities").is_some_and(Json::is_group)) else {
                let names = "\"io.modelcontextprotocol/protocolVersion\" and \"io.modelcontextprotocol/clientCapabilities\"";
                return wrong(WRONG, format!("_meta has to say {names}"));
            };
            if version != NEWEST {
                let mut more = format!(", \"data\": {{\"supported\": [\"{NEWEST}\"], \"requested\": ");
                write_text(&version, &mut more);
                more.push('}');
                return Err((OTHER_VERSION, "Unsupported protocol version".into(), more));
            }
        }
        let start = if older {
            String::new()
        } else {
            format!("\"resultType\": \"complete\", \"_meta\": {{\"io.modelcontextprotocol/serverInfo\": {}}}, ", self.info())
        };
        match method {
            "server/discover" if !older => {
                Ok(format!("{start}\"supportedVersions\": [\"{NEWEST}\"], \"capabilities\": {{\"tools\": {{}}}}, {KEEP}"))
            }
            "tools/list" => {
                let mut out = format!("{start}\"tools\": ");
                self.tools.describe_tools("inputSchema", &mut out);
                if !older {
                    let _ = write!(out, ", {KEEP}");
                }
                Ok(out)
            }
            "tools/call" => {
                let Some(name) = params.and_then(|p| p.get("name")).and_then(Json::text) else {
                    return wrong(WRONG, "say which tool to use, as \"name\"".into());
                };
                let Some(tool) = self.tools.tool(&name) else {
                    return wrong(WRONG, format!("Unknown tool: {name}"));
                };
                let nothing = Json::new("{}").unwrap();
                let done = tool.use_with(params.and_then(|p| p.get("arguments")).unwrap_or(nothing));
                let mut out = format!("{start}\"content\": [{{\"type\": \"text\", \"text\": ");
                write_text(done.as_ref().unwrap_or_else(|why| why), &mut out);
                let _ = write!(out, "}}], \"isError\": {}", done.is_err());
                Ok(out)
            }
            _ => wrong(UNKNOWN, format!("this program has no \"{method}\"")),
        }
    }
}
