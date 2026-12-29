//! "serve": a program that offers its tools to AI apps, talking the way such
//! an app does (MCP, over the program's input and output).
mod common;

use std::io::Write;
use std::process::Stdio;

struct Talk {
    /// What the program said back, one answer per line.
    said: Vec<String>,
    err: String,
}

/// Start the program, say these lines to it, and hang up.
fn talk(code: &str, lines: &[&str]) -> Talk {
    let mut child = common::program(code)
        .env("RITSU_SOURCE", "/somewhere/town.rit")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let all = lines.join("\n") + "\n";
    let writer = std::thread::spawn(move || {
        let _ = input.write_all(all.as_bytes());
    });
    let done = child.wait_with_output().unwrap();
    writer.join().unwrap();
    let err = String::from_utf8_lossy(&done.stderr).into_owned();
    assert_eq!(done.status.code(), Some(0), "{err}");
    let said = String::from_utf8(done.stdout).unwrap().lines().map(str::to_string).collect();
    Talk { said, err }
}

const TOWN: &str = r#"
tool weather(city is str) -> str:
    "Current weather for a city."
    print("looking up", city)
    return city + ": 31\n" + "sunny"

tool share(total is int, people is int) -> float:
    "Splits a bill."
    return total / people

print("starting")
serve [weather, share]
print("over")
"#;

const META: &str = r#""_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientCapabilities":{}}"#;
const START: &str = r#""result": {"resultType": "complete", "_meta": {"io.modelcontextprotocol/serverInfo": {"name": "town", "version": "1.0.0"}}, "#;

fn tools(end: &str) -> String {
    let schema = |properties: &str, required: &str| {
        format!(r#"{{"type": "object", "properties": {properties}, "required": [{required}], "additionalProperties": false}}"#)
    };
    format!(
        r#""tools": [{{"name": "weather", "description": "Current weather for a city.", "inputSchema": {}}}, {{"name": "share", "description": "Splits a bill.", "inputSchema": {}}}]{end}"#,
        schema(r#"{"city": {"type": "string"}}"#, r#""city""#),
        schema(r#"{"total": {"type": "integer"}, "people": {"type": "integer"}}"#, r#""total", "people""#)
    )
}

#[test]
fn an_ai_app_finds_and_uses_the_tools() {
    let ask = |id: &str, method: &str, params: &str| format!(r#"{{"jsonrpc":"2.0","id":{id},"method":"{method}","params":{{{params}{META}}}}}"#);
    let talk = talk(
        TOWN,
        &[
            &ask("1", "server/discover", ""),
            &ask("\"two\"", "tools/list", ""),
            r#"{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":7}}"#,
            &ask("3", "tools/call", r#""name":"weather","arguments":{"city":"Delhi"},"#),
            "",
            &ask("4", "tools/call", r#""name":"share","arguments":{"total":10,"people":4},"#),
        ],
    );
    let line = |id: &str, rest: &str| format!(r#"{{"jsonrpc": "2.0", "id": {id}, {START}{rest}}}}}"#);
    let kept = r#", "ttlMs": 3600000, "cacheScope": "public""#;
    let want = [
        line("1", &format!(r#""supportedVersions": ["2026-07-28"], "capabilities": {{"tools": {{}}}}{kept}"#)),
        line("\"two\"", &tools(kept)),
        line("3", r#""content": [{"type": "text", "text": "Delhi: 31\nsunny"}], "isError": false"#),
        line("4", r#""content": [{"type": "text", "text": "2.5"}], "isError": false"#),
    ];
    assert_eq!(talk.said, want);
    // Only answers may go to the app, so what is printed goes elsewhere.
    assert!(talk.err.starts_with("starting\nlooking up Delhi\nover\nmemory: "), "{}", talk.err);
    common::assert_nothing_leaked(&talk.err);
}

#[test]
fn an_older_app_is_understood_too() {
    for (asked, given) in [("2025-06-18", "2025-06-18"), ("2025-11-25", "2025-11-25"), ("1999-01-01", "2025-11-25")] {
        let hello = format!(r#"{{"jsonrpc":"2.0","id":0,"method":"initialize","params":{{"protocolVersion":"{asked}","capabilities":{{}},"clientInfo":{{"name":"x","version":"1"}}}}}}"#);
        let talk = talk(
            TOWN,
            &[
                &hello,
                r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
                r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#,
                r#"{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}"#,
                r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"share","arguments":{"total":9,"people":2}}}"#,
            ],
        );
        let want = [
            format!(r#"{{"jsonrpc": "2.0", "id": 0, "result": {{"protocolVersion": "{given}", "capabilities": {{"tools": {{}}}}, "serverInfo": {{"name": "town", "version": "1.0.0"}}}}}}"#),
            r#"{"jsonrpc": "2.0", "id": 1, "result": {}}"#.to_string(),
            format!(r#"{{"jsonrpc": "2.0", "id": 2, "result": {{{}}}}}"#, tools("")),
            r#"{"jsonrpc": "2.0", "id": 3, "result": {"content": [{"type": "text", "text": "4.5"}], "isError": false}}"#.to_string(),
        ];
        assert_eq!(talk.said, want);
    }
}

/// A mistake by the app, or a tool that fails, gets an answer. The program goes on.
#[test]
fn mistakes_get_an_answer_and_the_program_goes_on() {
    let call = |params: &str| format!(r#"{{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{{{params}{META}}}}}"#);
    let error = |id: &str, code: i32, message: &str, more: &str| {
        format!(r#"{{"jsonrpc": "2.0", "id": {id}, "error": {{"code": {code}, "message": "{message}"{more}}}}}"#)
    };
    let failed = |text: &str| format!(r#"{{"jsonrpc": "2.0", "id": 5, {START}"content": [{{"type": "text", "text": "{text}"}}], "isError": true}}}}"#);
    let no_meta = r#"_meta has to say \"io.modelcontextprotocol/protocolVersion\" and \"io.modelcontextprotocol/clientCapabilities\""#;
    let cases: Vec<(String, String)> = vec![
        ("{\"jsonrpc\"".into(), error("null", -32700, r#"this JSON is broken at letter 11: expected \":\""#, "")),
        // A tab has to be written as \\t. This one may not come back in the answer.
        ("{\"id\":\"a\tb\",\"method\":\"ping\"}".into(), error("null", -32700, "this JSON is broken at letter 9: expected a closing quote", "")),
        ("[]".into(), error("null", -32600, "this is not a request", "")),
        (r#"{"jsonrpc":"2.0","id":5}"#.into(), error("5", -32600, "this is not a request", "")),
        (r#"{"jsonrpc":"2.0","id":null,"method":"ping"}"#.into(), error("null", -32600, "the id has to be text or a whole number", "")),
        (format!(r#"{{"jsonrpc":"2.0","id":5,"method":"prompts/list","params":{{{META}}}}}"#), error("5", -32601, "this program has no \\\"prompts/list\\\"", "")),
        (r#"{"jsonrpc":"2.0","id":5,"method":"tools/list"}"#.into(), error("5", -32602, no_meta, "")),
        (
            r#"{"jsonrpc":"2.0","id":5,"method":"tools/list","params":{"_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28"}}}"#.into(),
            error("5", -32602, no_meta, ""),
        ),
        (
            r#"{"jsonrpc":"2.0","id":5,"method":"tools/list","params":{"_meta":{"io.modelcontextprotocol/protocolVersion":"2031-01-01","io.modelcontextprotocol/clientCapabilities":{}}}}"#.into(),
            error("5", -32022, "Unsupported protocol version", r#", "data": {"supported": ["2026-07-28"], "requested": "2031-01-01"}"#),
        ),
        (call(r#""name":"wether","#), error("5", -32602, "Unknown tool: wether", "")),
        (call(""), error("5", -32602, "say which tool to use, as \\\"name\\\"", "")),
        (call(r#""name":"share","arguments":{"total":1},"#), failed(r#"the inputs are wrong: the JSON has no \"people\""#)),
        (call(r#""name":"share","arguments":{"total":1,"people":"two"},"#), failed("the inputs are wrong: in the JSON, people is text, not an int")),
        (call(r#""name":"share","arguments":[1],"#), failed("the inputs are wrong: the JSON is a list, not a group")),
        (call(r#""name":"share","arguments":{"total":1,"people":0},"#), failed("division by zero")),
    ];
    let mut lines: Vec<&str> = cases.iter().map(|(asked, _)| asked.as_str()).collect();
    let last = call(r#""name":"share","arguments":{"total":1,"people":1},"#);
    lines.push(&last);
    // An answer to something that was never asked needs no answer itself.
    lines.push(r#"{"jsonrpc":"2.0","id":9,"result":{}}"#);
    let talk = talk(TOWN, &lines);
    for (said, (asked, want)) in talk.said.iter().zip(&cases) {
        assert_eq!(said, want, "{asked}");
    }
    assert_eq!(talk.said.len(), cases.len() + 1);
    assert!(talk.said.last().unwrap().contains(r#""text": "1.0""#));
    assert!(talk.err.contains("line 9: division by zero\n"), "{}", talk.err);
}

/// A server runs for a long time, so nothing may be left behind, not even by
/// a tool that was given the wrong inputs.
#[test]
fn many_calls_leave_nothing_behind() {
    let good = format!(r#"{{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{{"name":"pick","arguments":{{"from":[{{"name":"a","tags":["x","y"]}},{{"name":"b","tags":[]}}]}},{META}}}}}"#);
    let bad = good.replace(r#""tags":[]"#, r#""tags":[1]"#);
    let twice = good.replace(r#""name":"b""#, r#""name":"b","name":"c""#);
    let code = "group Item(name is str, tags is list[str])\ntool pick(from is list[Item]) -> Item:\n    \"Picks the last.\"\n    from.add(from[0])\n    return from[1]\nserve [pick]\n";
    let lines: Vec<&str> = (0..3000).map(|i| [good.as_str(), &bad, &twice][i % 3]).collect();
    let talk = talk(code, &lines);
    assert_eq!(talk.said.len(), 3000);
    assert!(talk.said[0].contains(r#""text": "{\"name\": \"b\", \"tags\": []}""#), "{}", talk.said[0]);
    assert!(talk.said[1].contains("in the JSON, from[1].tags[0] is 1, not a str"), "{}", talk.said[1]);
    assert!(talk.said[2].contains(r#"\"c\""#), "{}", talk.said[2]);
    common::assert_nothing_leaked(&talk.err);
}

/// Failing tools must not use up threads or stacks either.
#[test]
fn many_failures_do_not_wear_the_program_out() {
    let bad = format!(r#"{{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{{"name":"share","arguments":{{"total":1,"people":0}},{META}}}}}"#);
    let talk = talk(TOWN, &vec![bad.as_str(); 10_000]);
    assert_eq!(talk.said.len(), 10_000);
    assert!(talk.said.iter().all(|s| s.contains("division by zero")));
}
