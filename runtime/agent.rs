//! Agents: asking Claude something, and running the tools it wants to use
//! until it has an answer.

use std::env;
use std::thread::sleep;
use std::time::{Duration, Instant};

use crate::fail;
use crate::http::{self, Headers};
use crate::json::{Json, write_text};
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
    match ask(agent, unsafe { text(question) }) {
        Ok(answer) => new_text(&answer),
        Err(why) => fail(line, &why),
    }
}

fn senseless(why: impl std::fmt::Display) -> String {
    format!("Claude's answer makes no sense: {why}")
}

fn ask(agent: &Agent, question: &str) -> Result<String> {
    let headers = headers(agent)?;
    if question.trim().is_empty() {
        return Err("there is nothing to ask; this text is empty".into());
    }
    let mut talk = opening(agent, question);
    let mut asked_again = false;
    for round in 1..=MOST_ROUNDS {
        let reply = send(&headers, &format!("{talk}]}}"))?;
        let reply = Json::new(&reply).map_err(senseless)?;
        let content = reply.get("content");
        let blocks = content.map(Json::items).unwrap_or_default();
        let why = reply.get("stop_reason").and_then(Json::text).ok_or_else(|| senseless("it does not say why it stopped"))?;
        match why.as_str() {
            "tool_use" | "pause_turn" => {
                let (Some(content), true) = (content, round < MOST_ROUNDS) else { break };
                // What the model said has to come back exactly as it was.
                let (said, blocks) = keep(content, blocks);
                talk.push_str(&format!(", {{\"role\": \"assistant\", \"content\": {said}}}"));
                if why == "tool_use" {
                    let results = use_tools(agent, &blocks)?;
                    talk.push_str(&format!(", {{\"role\": \"user\", \"content\": [{results}]}}"));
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
            _ => return answer(agent, &blocks),
        }
    }
    Err(format!("{} asked for tools {MOST_ROUNDS} times without coming to an answer", agent.name()))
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

/// Everything up to and including the question. Only the end is missing, so
/// that what is said next can be added.
fn opening(agent: &Agent, question: &str) -> String {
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
        // The whole talk is sent again after each use of a tool. This makes
        // the part that was sent before much cheaper.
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
    out.push_str(", \"messages\": [{\"role\": \"user\", \"content\": ");
    write_text(question, &mut out);
    out.push('}');
    out
}

fn kind_of(block: &Json) -> String {
    block.get("type").and_then(Json::text).unwrap_or_default()
}

/// What to send back of a turn, and its parts. If another model took over in
/// the middle, what the first one thought and wanted to use is left out.
fn keep<'a>(content: Json<'a>, blocks: Vec<Json<'a>>) -> (String, Vec<Json<'a>>) {
    let Some(switch) = blocks.iter().rposition(|b| kind_of(b) == "fallback") else {
        return (content.source().to_string(), blocks);
    };
    let kept = |(i, block): &(usize, Json)| *i >= switch || matches!(kind_of(block).as_str(), "text" | "fallback");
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
            Some(seconds) => sleep(Duration::from_secs(seconds)),
            None => return Err(why),
        }
    }
}
