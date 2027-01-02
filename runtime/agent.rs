//! Agents: asking Claude something, and running the tools it wants to use
//! until it has an answer.

use std::env;
use std::thread::sleep;
use std::time::{Duration, Instant};

use crate::http::{self, Headers};
use crate::json::{Json, write_text};
use crate::or_fail;
use crate::tools::{Agent, describe, describe_group};
use crate::values::{Str, new_text, text};

const SITE: &str = "https://api.anthropic.com";
const VERSION: &str = "2026-10-21";
/// The most a model may write at a time. More than this could take longer
/// than a connection stays open.
const LONGEST: usize = 16000;
/// Models can think for a long time before they answer.
const WAIT: Duration = Duration::from_secs(600);
/// A model that never comes to an answer would cost money for ever.
const MOST_ROUNDS: usize = 50;
/// How many seconds to wait before asking a busy model again, each time.
const PAUSES: [u64; 2] = [1, 5];
const LONGEST_PAUSE: u64 = 60;

/// Models that can decline a question that is fine. Claude then has another
/// model answer it, if told that this is allowed.
const CAN_DECLINE: [&str; 4] = ["claude-fable-5", "claude-opus-5", "claude-sonnet-5-5", "claude-sonnet-5-6"];
const FALLBACK: &str = "server-side-fallback-2026-07-01";

type Result<T> = std::result::Result<T, String>;

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_agent_ask(agent: &Agent, question: *const Str, line: i64) -> *mut Str {
    new_text(&or_fail(ask(agent, unsafe { text(question) }), line))
}

/// Go on with a conversation. `before` is its messages so far, and those that
/// it has now are put in `after`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rt_agent_go_on(agent: &Agent, question: *const Str, before: *const Str, after: *mut *mut Str, used: *mut i64, line: i64) -> *mut Str {
    let (messages, said) = or_fail(go_on(agent, unsafe { text(question) }, unsafe { text(before) }, unsafe { &mut *used }), line);
    unsafe { *after = new_text(&messages) };
    drop(messages);
    new_text(&said)
}

fn senseless(why: impl std::fmt::Display) -> String {
    format!("Claude's answer makes no sense: {why}")
}

fn ask(agent: &Agent, question: &str) -> Result<String> {
    let headers = headers(agent)?;
    talk(agent, &headers, &opening(agent, false), &mut String::new(), question, &mut 0)
}

/// Gives back all the messages there are now, and the answer.
fn go_on(agent: &Agent, question: &str, before: &str, used: &mut i64) -> Result<(String, String)> {
    let mut messages = earlier(before)?.to_string();
    let headers = headers(agent)?;
    let said = talk(agent, &headers, &opening(agent, true), &mut messages, question, used)?;
    Ok((format!("[{messages}]"), said))
}

/// The messages in a conversation without the brackets around them. They can
/// come from a file or from someone else, so they may be anything.
fn earlier(messages: &str) -> Result<&str> {
    if messages.is_empty() {
        return Ok("");
    }
    let known = |message: &Json| message.get("role").is_some() && message.get("content").is_some();
    let whole = Json::new(messages).ok().filter(|all| all.source().starts_with('[') && all.items().iter().all(known));
    let inside = whole.and_then(|all| all.source().strip_prefix('[')?.strip_suffix(']'));
    inside.map(str::trim).ok_or_else(|| "this conversation can't go on, because its messages are not what an agent keeps in them".into())
}

/// Add the tokens that a reply took to those used so far.
fn count(reply: Json, used: &mut i64) {
    let Some(usage) = reply.get("usage") else { return };
    for name in ["input_tokens", "output_tokens", "cache_creation_input_tokens", "cache_read_input_tokens"] {
        *used = used.saturating_add(usage.get(name).and_then(Json::int).unwrap_or(0));
    }
}

/// Ask the next question, and add it to the messages with all that comes after it.
fn talk(agent: &Agent, headers: &Headers, opening: &str, messages: &mut String, question: &str, used: &mut i64) -> Result<String> {
    if question.trim().is_empty() {
        return Err("there is nothing to ask; this text is empty".into());
    }
    if !messages.is_empty() {
        messages.push_str(", ");
    }
    messages.push_str("{\"role\": \"user\", \"content\": ");
    write_text(question, messages);
    messages.push('}');
    let mut asked_again = false;
    let most = if agent.rounds == 0 { MOST_ROUNDS } else { agent.rounds };
    let before = *used;
    for round in 1..=most {
        let reply = send(headers, &format!("{opening}{messages}]}}"))?;
        let reply = Json::new(&reply).map_err(senseless)?;
        count(reply, used);
        let content = reply.get("content");
        let blocks = content.map(Json::items).unwrap_or_default();
        let why = reply.get("stop_reason").and_then(Json::text).ok_or_else(|| senseless("it does not say why it stopped"))?;
        match why.as_str() {
            "tool_use" | "pause_turn" => {
                let (Some(content), true) = (content, round < most) else { break };
                let taken = used.saturating_sub(before);
                if agent.tokens > 0 && taken >= agent.tokens as i64 {
                    return Err(format!("{} has used {taken} tokens on this question without an answer; its limit is {}", agent.name(), agent.tokens));
                }
                // What the model said has to come back exactly as it was.
                let (said, blocks) = keep(content, blocks);
                if says_something(&blocks) {
                    add(messages, "assistant", &said);
                }
                if why == "tool_use" {
                    let results = use_tools(agent, &blocks)?;
                    add(messages, "user", &format!("[{results}]"));
                }
            }
            "refusal" => {
                let about = reply.get("stop_details").and_then(|d| d.get("category")).and_then(Json::text);
                return Err(format!("the model declined to answer this{}", about.map_or(String::new(), |a| format!(" ({a})"))));
            }
            "max_tokens" => return Err("the answer was too long, so it was cut off".into()),
            "model_context_window_exceeded" => return Err("this became too long for the model".into()),
            // Another try can work.
            "schema_enforcement_failed" if !asked_again => asked_again = true,
            "schema_enforcement_failed" => return Err("the model could not give its answer in the wanted form".into()),
            _ => {
                let answer = answer(agent, &blocks)?;
                // Claude does not take back a message with nothing in it.
                if let Some(content) = content {
                    let (said, blocks) = keep(content, blocks);
                    if says_something(&blocks) {
                        add(messages, "assistant", &said);
                    }
                }
                return Ok(answer);
            }
        }
    }
    let times = if most == 1 { "once" } else { &format!("{most} times") };
    Err(format!("{} asked for tools {times} without coming to an answer", agent.name()))
}

fn add(messages: &mut String, role: &str, content: &str) {
    messages.push_str(&format!(", {{\"role\": \"{role}\", \"content\": {content}}}"));
}

fn headers(agent: &Agent) -> Result<Headers> {
    let key = env::var("ANTHROPIC_API_KEY").unwrap_or_default();
    let key = key.trim();
    if key.is_empty() {
        return Err("an agent needs a key for Claude. Put yours in ANTHROPIC_API_KEY; it is made at https://platform.claude.com".into());
    }
    if !key.bytes().all(|b| b.is_ascii_graphic()) {
        return Err("the key in ANTHROPIC_API_KEY has a letter that is never in a key".into());
    }
    let mut headers = vec![("content-type", "application/json"), ("x-api-key", key), ("anthropic-version", VERSION)];
    if can_decline(agent) {
        headers.push(("anthropic-beta", FALLBACK));
    }
    Ok(headers.into_iter().map(|(name, value)| (name.to_string(), value.to_string())).collect())
}

fn can_decline(agent: &Agent) -> bool {
    CAN_DECLINE.iter().any(|name| agent.model().starts_with(name))
}

/// Everything up to the messages, which are added each time.
fn opening(agent: &Agent, goes_on: bool) -> String {
    let mut out = String::from("{\"model\": ");
    write_text(agent.model(), &mut out);
    out.push_str(&format!(", \"max_tokens\": {LONGEST}"));
    if !agent.about().is_empty() {
        out.push_str(", \"system\": ");
        write_text(agent.about(), &mut out);
    }
    if !agent.tools().is_empty() {
        out.push_str(", \"tools\": ");
        agent.describe_tools("input_schema", &mut out);
    }
    if goes_on || !agent.tools().is_empty() {
        // The whole talk is sent again after each use of a tool, and with each
        // question. This makes the part that was sent before much cheaper.
        out.push_str(", \"cache_control\": {\"type\": \"ephemeral\"}");
    }
    if can_decline(agent) {
        out.push_str(", \"fallbacks\": \"default\"");
    }
    if let Some(kind) = agent.answer() {
        out.push_str(", \"output_config\": {\"format\": {\"type\": \"json_schema\", \"schema\": ");
        // An answer has to be a group, so anything else is put in one.
        if kind.tag == 5 { describe(kind, true, &mut out) } else { describe_group(&[("answer", kind, true)], true, &mut out) }
        out.push_str("}}");
    }
    out.push_str(", \"messages\": [");
    out
}

fn kind_of(block: &Json) -> String {
    block.get("type").and_then(Json::text).unwrap_or_default()
}

/// Whether there is more to these parts than thoughts, which can't be all that
/// a message has.
fn says_something(blocks: &[Json]) -> bool {
    blocks.iter().any(|block| !matches!(kind_of(block).as_str(), "thinking" | "redacted_thinking"))
}

/// What to send back of a turn, and its parts. If another model took over in
/// the middle, what the first one thought and wanted to use is left out, and so
/// is any text with nothing in it, which Claude does not take back.
fn keep<'a>(content: Json<'a>, blocks: Vec<Json<'a>>) -> (String, Vec<Json<'a>>) {
    let blank = |block: &Json| kind_of(block) == "text" && block.get("text").and_then(Json::text).is_some_and(|t| t.trim().is_empty());
    let switch = blocks.iter().rposition(|b| kind_of(b) == "fallback");
    if switch.is_none() && !blocks.iter().any(blank) {
        return (content.source().to_string(), blocks);
    }
    let kept = |(i, block): &(usize, Json)| !blank(block) && (*i >= switch.unwrap_or(0) || matches!(kind_of(block).as_str(), "text" | "fallback"));
    let blocks: Vec<Json> = blocks.into_iter().enumerate().filter(kept).map(|(_, block)| block).collect();
    let sources: Vec<&str> = blocks.iter().map(|b| b.source()).collect();
    (format!("[{}]", sources.join(", ")), blocks)
}

/// Run every tool the model asked for, and say how it went.
fn use_tools(agent: &Agent, blocks: &[Json]) -> Result<String> {
    let mut results = Vec::new();
    for block in blocks.iter().filter(|b| kind_of(b) == "tool_use") {
        let (Some(id), Some(name), Some(input)) = (block.get("id"), block.get("name").and_then(Json::text), block.get("input")) else {
            return Err(senseless("it wants to use a tool without saying which"));
        };
        let done = match agent.tool(&name) {
            Some(tool) => tool.use_with(input),
            None => Err(format!("there is no tool called {name:?}")),
        };
        let mut result = format!("{{\"type\": \"tool_result\", \"tool_use_id\": {}, \"content\": ", id.source());
        write_text(done.as_ref().unwrap_or_else(|why| why), &mut result);
        result.push_str(if done.is_ok() { "}" } else { ", \"is_error\": true}" });
        results.push(result);
    }
    if results.is_empty() {
        return Err(senseless("it wants to use a tool without saying which"));
    }
    Ok(results.join(", "))
}

fn answer(agent: &Agent, blocks: &[Json]) -> Result<String> {
    let said: String = blocks.iter().filter(|b| kind_of(b) == "text").filter_map(|b| b.get("text")?.text()).collect();
    if agent.answer().is_none_or(|kind| kind.tag == 5) {
        return Ok(said);
    }
    let answer = Json::new(&said).map_err(senseless)?.get("answer").map(|a| a.source().to_string());
    answer.ok_or_else(|| senseless("the part it was asked for is missing"))
}

/// Send the talk so far, more than once if Claude is busy.
fn send(headers: &Headers, body: &str) -> Result<String> {
    let site = env::var("ANTHROPIC_BASE_URL").ok().filter(|s| !s.trim().is_empty());
    let url = format!("{}/v1/messages", site.as_deref().unwrap_or(SITE).trim().trim_end_matches('/'));
    let mut pauses = PAUSES.into_iter();
    loop {
        let start = Instant::now();
        let (why, pause) = match http::post(&url, headers, body, WAIT) {
            Ok((answer, _)) if answer.status == 200 => return Ok(answer.body),
            Ok((answer, answered)) => {
                let error = Json::new(&answer.body).ok().and_then(|b| b.get("error"));
                let message = error.and_then(|e| e.get("message")).and_then(Json::text).unwrap_or(answer.reason);
                let hint = if answer.status == 401 { ". Check the key in ANTHROPIC_API_KEY" } else { "" };
                let code = error.and_then(|e| e.get("details")).and_then(|d| d.get("error_code")).and_then(Json::text);
                let busy = matches!(answer.status, 408 | 409 | 429 | 500..) && code.as_deref() != Some("enforced_spend_limit_reached");
                let wanted = http::find(&answered, "retry-after").and_then(|s| s.trim().parse::<u64>().ok());
                let pause = pauses.next().filter(|_| busy).map(|usual| wanted.unwrap_or(usual));
                (format!("Claude answered {}: {}{hint}", answer.status, message.trim_end_matches('.')), pause)
            }
            // After a long wait another try would only take as long again.
            Err(why) => (why, pauses.next().filter(|_| start.elapsed().as_secs() < LONGEST_PAUSE)),
        };
        match pause.filter(|seconds| *seconds <= LONGEST_PAUSE) {
            Some(seconds) => {
                let _resting = crate::web::rest();
                sleep(Duration::from_secs(seconds));
            }
            None => return Err(why),
        }
    }
}
