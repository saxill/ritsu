//! Agents, against a fake model that runs inside the test. No key is needed
//! and nothing is paid for.
mod common;

use std::sync::{Arc, Mutex};

use common::{Ran, Request, answer, run, serve};

/// A model that gives these answers, one after another, and keeps what it was asked.
struct Model {
    site: String,
    asked: Arc<Mutex<Vec<Request>>>,
}

impl Model {
    fn answers(replies: &[String]) -> Model {
        let asked = Arc::new(Mutex::new(Vec::new()));
        let (seen, replies) = (asked.clone(), replies.to_vec());
        let port = serve(move |request| {
            let mut seen = seen.lock().unwrap();
            seen.push(request);
            replies.get(seen.len() - 1).cloned().unwrap_or_else(|| answer("500 Too many questions", "", "{}"))
        });
        Model { site: format!("http://127.0.0.1:{port}"), asked }
    }

    fn run(&self, code: &str) -> Ran {
        run(code, &[("ANTHROPIC_BASE_URL", &self.site), ("ANTHROPIC_API_KEY", "test-key")])
    }

    fn output(&self, code: &str) -> String {
        let ran = self.run(code);
        assert_eq!(ran.status, Some(0), "{}", ran.err);
        ran.out
    }

    fn bodies(&self) -> Vec<String> {
        self.asked.lock().unwrap().iter().map(|r| r.body.clone()).collect()
    }
}

/// What the model says, as the API sends it.
fn says(stop: &str, content: &str) -> String {
    answer("200 OK", "", &format!(r#"{{"id":"msg_1","type":"message","role":"assistant","content":{content},"stop_reason":"{stop}"}}"#))
}

fn text(text: &str) -> String {
    says("end_turn", &format!(r#"[{{"type":"text","text":"{text}"}}]"#))
}

const HELPER: &str = r#"
tool weather(city is str) -> str:
    "Current weather for a city."
    if city == "Atlantis":
        x = [1]
        print(x[5])
    return city + ": 31"

agent helper:
    "You plan days out."
    model: "claude-opus-5-6"
    tools: [weather]
"#;

const START: &str = concat!(
    r#"{"model": "claude-opus-5-6", "max_tokens": 16000, "system": "You plan days out.", "#,
    r#""tools": [{"name": "weather", "description": "Current weather for a city.", "input_schema": "#,
    r#"{"type": "object", "properties": {"city": {"type": "string"}}, "required": ["city"], "additionalProperties": false}}], "#,
    r#""cache_control": {"type": "ephemeral"}, "fallbacks": "default", "messages": "#,
    r#"[{"role": "user", "content": "Umbrella in \"Delhi\"?"}"#
);

#[test]
fn an_agent_uses_its_tool_and_answers() {
    // Spaces and fields that Ritsu knows nothing about have to come back untouched.
    let used = r#"[{"type":"thinking","thinking":"","signature":"sig=="}, {"type":"tool_use", "id":"t1","name":"weather","input":{"city":"Delhi"},"new":[1.0]}]"#;
    let model = Model::answers(&[says("tool_use", used), text("No, it is 31.")]);
    let code = format!("{HELPER}\nprint(helper.ask(\"Umbrella in \\\"Delhi\\\"?\"))\n");
    assert_eq!(model.output(&code), "No, it is 31.\n");
    let result = r#"{"role": "user", "content": [{"type": "tool_result", "tool_use_id": "t1", "content": "Delhi: 31"}]}"#;
    let bodies = model.bodies();
    assert_eq!(bodies[0], format!("{START}]}}"));
    assert_eq!(bodies[1], format!("{START}, {{\"role\": \"assistant\", \"content\": {used}}}, {result}]}}"));
    assert_eq!(bodies.len(), 2);
    for request in model.asked.lock().unwrap().iter() {
        assert_eq!(request.line, "POST /v1/messages HTTP/1.1");
        assert_eq!(request.header("x-api-key"), Some("test-key"));
        assert_eq!(request.header("anthropic-version"), Some("2026-10-21"));
        assert_eq!(request.header("anthropic-beta"), Some("server-side-fallback-2026-07-01"));
        assert_eq!(request.header("content-type"), Some("application/json"));
    }
}

/// The model hears what went wrong and can try something else. The person who
/// runs the program sees it too.
#[test]
fn a_tool_that_fails_does_not_end_the_program() {
    let used = concat!(
        r#"[{"type":"tool_use","id":"a","name":"weather","input":{"city":"Atlantis"}},"#,
        r#"{"type":"tool_use","id":"b","name":"weather","input":{"town":"Leh"}},"#,
        r#"{"type":"tool_use","id":"c","name":"wether","input":{}},"#,
        r#"{"type":"tool_use","id":"d","name":"weather","input":{"city":"Leh"}}]"#
    );
    let model = Model::answers(&[says("tool_use", used), text("ok")]);
    let ran = common::program(&format!("{HELPER}\nprint(helper.ask(\"x\"))\n"))
        .envs([("ANTHROPIC_BASE_URL", model.site.as_str()), ("ANTHROPIC_API_KEY", "k")])
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&ran.stdout), "ok\n");
    let said = String::from_utf8_lossy(&ran.stderr).into_owned();
    assert!(said.starts_with("line 6: position 5 is outside a list of 1\n"), "{said}");
    common::assert_nothing_leaked(&said);
    let results = concat!(
        r#"{"role": "user", "content": [{"type": "tool_result", "tool_use_id": "a", "content": "position 5 is outside a list of 1", "is_error": true}, "#,
        r#"{"type": "tool_result", "tool_use_id": "b", "content": "the inputs are wrong: the JSON has no \"city\"", "is_error": true}, "#,
        r#"{"type": "tool_result", "tool_use_id": "c", "content": "there is no tool called \"wether\"", "is_error": true}, "#,
        r#"{"type": "tool_result", "tool_use_id": "d", "content": "Leh: 31"}]}]}"#
    );
    let last = model.bodies().pop().unwrap();
    assert!(last.ends_with(results), "{last}");
}

#[test]
fn inputs_and_results_of_every_kind_reach_the_tool() {
    let code = r#"
group City(name is str, temps is list[float])

tool mix(n is int, x is float, yes is bool, cities is list[City], at is (lat is float, lon is float)) -> list[City]:
    "Mixes"
    "everything."
    cities.add(City((n -> str) + (yes -> str), [x, at.lat, at.lon]))
    return cities

tool count(n is int) -> int:
    "Counts."
    return n + 1

tool nothing():
    "Does nothing."
    print("ran")

agent a:
    model: "claude-haiku-4-5"
    tools: [mix, count, nothing]

print(a.ask("go"))
"#;
    let used = concat!(
        r#"[{"type":"tool_use","id":"1","name":"mix","input":{"n":7,"x":1,"yes":true,"cities":[{"name":"Leh","temps":[2.5]}],"at":{"lat":1.5,"lon":-2}}},"#,
        r#"{"type":"tool_use","id":"2","name":"count","input":{"n":41}},{"type":"tool_use","id":"3","name":"nothing","input":{}}]"#
    );
    let model = Model::answers(&[says("tool_use", used), text("ok")]);
    assert_eq!(model.output(code), "ran\nok\n");
    let bodies = model.bodies();
    let city = r#"{"type": "object", "properties": {"name": {"type": "string"}, "temps": {"type": "array", "items": {"type": "number"}}}, "required": ["name", "temps"], "additionalProperties": false}"#;
    let at = r#"{"type": "object", "properties": {"lat": {"type": "number"}, "lon": {"type": "number"}}, "required": ["lat", "lon"], "additionalProperties": false}"#;
    let start = format!(
        concat!(
            r#"{{"model": "claude-haiku-4-5", "max_tokens": 16000, "tools": [{{"name": "mix", "description": "Mixes\neverything.", "input_schema": "#,
            r#"{{"type": "object", "properties": {{"n": {{"type": "integer"}}, "x": {{"type": "number"}}, "yes": {{"type": "boolean"}}, "#,
            r#""cities": {{"type": "array", "items": {}}}, "at": {}}}, "required": ["n", "x", "yes", "cities", "at"], "additionalProperties": false}}}}, "#,
            r#"{{"name": "count", "description": "Counts.", "input_schema": {{"type": "object", "properties": {{"n": {{"type": "integer"}}}}, "required": ["n"], "additionalProperties": false}}}}, "#,
            r#"{{"name": "nothing", "description": "Does nothing.", "input_schema": {{"type": "object", "properties": {{}}, "additionalProperties": false}}}}], "#,
            r#""cache_control": {{"type": "ephemeral"}}, "messages": [{{"role": "user", "content": "go"}}"#
        ),
        city, at
    );
    assert_eq!(bodies[0], format!("{start}]}}"));
    let results = concat!(
        r#"[{"type": "tool_result", "tool_use_id": "1", "content": "[{\"name\": \"Leh\", \"temps\": [2.5]}, {\"name\": \"7True\", \"temps\": [1.0, 1.5, -2.0]}]"}, "#,
        r#"{"type": "tool_result", "tool_use_id": "2", "content": "42"}, {"type": "tool_result", "tool_use_id": "3", "content": "done"}]}]}"#
    );
    assert!(bodies[1].ends_with(results), "{}", bodies[1]);
}

const PLAIN: &str = "agent a:\n    model: \"claude-haiku-5-5\"\n\n";

#[test]
fn an_agent_without_tools_just_answers() {
    let model = Model::answers(&[says("end_turn", r#"[{"type":"thinking","thinking":"hm"},{"type":"text","text":"caf\u00e9 "},{"type":"text","text":"😀\n"}]"#)]);
    let code = format!("{PLAIN}func ask(what is str):\n    return a.ask(what)\nprint(ask(\"é?\"))\n");
    assert_eq!(model.output(&code), "café 😀\n\n");
    assert_eq!(model.bodies(), [r#"{"model": "claude-haiku-5-5", "max_tokens": 16000, "messages": [{"role": "user", "content": "é?"}]}"#]);
    assert_eq!(model.asked.lock().unwrap()[0].header("anthropic-beta"), None);
}

#[test]
fn an_answer_can_be_turned_into_a_type() {
    let model = Model::answers(&[
        text(r#"{\"name\": \"Leh\", \"temp\": 3}"#),
        text(r#"{\"answer\": [\"a\", \"b\"]}"#),
        text(r#"{\"answer\": true}"#),
        text(r#"{\"answer\": 12}"#),
    ]);
    let code = "group City(name is str, temp is int)\ncity = a.ask(\"1\") -> City\nprint(city.name, city.temp)\nfor x in (a.ask(\"2\") -> list[str]):\n    print(x)\nif a.ask(\"3\") -> bool:\n    print((a.ask(\"4\") -> int) + 1)\n";
    assert_eq!(model.output(&format!("{PLAIN}{code}")), "Leh 3\na\nb\n13\n");
    let wanted = |schema: &str| {
        format!(r#""output_config": {{"format": {{"type": "json_schema", "schema": {{"type": "object", "properties": {schema}, "additionalProperties": false}}}}}}, "messages""#)
    };
    let bodies = model.bodies();
    for (body, schema) in bodies.iter().zip([
        r#"{"name": {"type": "string"}, "temp": {"type": "integer"}}, "required": ["name", "temp"]"#,
        r#"{"answer": {"type": "array", "items": {"type": "string"}}}, "required": ["answer"]"#,
        r#"{"answer": {"type": "boolean"}}, "required": ["answer"]"#,
        r#"{"answer": {"type": "integer"}}, "required": ["answer"]"#,
    ]) {
        assert!(body.contains(&wanted(schema)), "{body}");
    }
}

#[test]
fn a_long_turn_is_continued() {
    let model = Model::answers(&[says("pause_turn", r#"[{"type":"text","text":"wait"}]"#), text("done")]);
    assert_eq!(model.output(&format!("{PLAIN}print(a.ask(\"q\"))\n")), "done\n");
    let end = r#"[{"role": "user", "content": "q"}, {"role": "assistant", "content": [{"type":"text","text":"wait"}]}]}"#;
    assert!(model.bodies()[1].ends_with(end), "{}", model.bodies()[1]);
}

/// When another model takes over, what the first one was thinking may not be sent back.
#[test]
fn a_turn_that_another_model_took_over_is_sent_back_the_right_way() {
    let block = |kind: &str, rest: &str| format!(r#"{{"type":"{kind}"{rest}}}"#);
    let use_tool = |id: &str| block("tool_use", &format!(r#","id":"{id}","name":"weather","input":{{"city":"{id}"}}"#));
    let (said, switch, thought) = (block("text", r#","text":"so""#), block("fallback", r#","to":{"model":"m"}"#), block("thinking", r#","signature":"2""#));
    let content = format!("[{},{},{said},{switch},{thought},{}]", block("thinking", r#","signature":"1""#), use_tool("old"), use_tool("new"));
    let model = Model::answers(&[says("tool_use", &content), text("ok")]);
    assert_eq!(model.output(&format!("{HELPER}\nprint(helper.ask(\"q\"))\n")), "ok\n");
    let want = format!(
        r#"{{"role": "assistant", "content": [{said}, {switch}, {thought}, {}]}}, {{"role": "user", "content": [{{"type": "tool_result", "tool_use_id": "new", "content": "new: 31"}}]}}]}}"#,
        use_tool("new")
    );
    assert!(model.bodies()[1].ends_with(&want), "{}", model.bodies()[1]);
}

#[test]
fn a_busy_model_is_asked_again() {
    let busy = |headers: &str| answer("529 Overloaded", headers, r#"{"type":"error","error":{"type":"overloaded_error","message":"Overloaded"}}"#);
    let model = Model::answers(&[busy(""), busy("Retry-After: 0\r\n"), text("hi")]);
    assert_eq!(model.output(&format!("{PLAIN}print(a.ask(\"q\"))\n")), "hi\n");
    let bodies = model.bodies();
    assert!(bodies.len() == 3 && bodies.iter().all(|b| *b == bodies[0]), "{bodies:?}");
}

/// What the first line of the message is, and how often the model was asked.
#[test]
fn trouble_with_the_model_is_explained() {
    let wrong = |status: &str, headers: &str, kind: &str, message: &str, more: &str| {
        answer(status, headers, &format!(r#"{{"type":"error","error":{{"type":"{kind}","message":"{message}"{more}}}}}"#))
    };
    let refused = answer("200 OK", "", r#"{"content":[],"stop_reason":"refusal","stop_details":{"category":"cyber"}}"#);
    let limit = r#","details":{"error_code":"enforced_spend_limit_reached"}"#;
    let odd = says("schema_enforcement_failed", "[]");
    let cases = [
        (vec![wrong("401 Unauthorized", "", "authentication_error", "invalid x-api-key", "")], 1, "Claude answered 401: invalid x-api-key. Check the key in ANTHROPIC_API_KEY"),
        (vec![wrong("404 Not Found", "", "not_found_error", "model: claude-x", "")], 1, "Claude answered 404: model: claude-x"),
        (vec![wrong("429 Too Many Requests", "", "rate_limit_error", "Spend limit reached", limit)], 1, "Claude answered 429: Spend limit reached"),
        (vec![wrong("429 Too Many Requests", "Retry-After: 900\r\n", "rate_limit_error", "Slow down", "")], 1, "Claude answered 429: Slow down"),
        (vec![refused], 1, "the model declined to answer this (cyber)"),
        (vec![says("max_tokens", r#"[{"type":"text","text":"half"}]"#)], 1, "the answer was too long, so it was cut off"),
        (vec![odd.clone(), odd], 2, "the model could not give its answer in the wanted form"),
        (vec![answer("200 OK", "", "<html>")], 1, "Claude's answer makes no sense: this JSON is broken at letter 1: expected a value"),
        (vec![answer("200 OK", "", r#"{"content":[]}"#)], 1, "Claude's answer makes no sense: it does not say why it stopped"),
    ];
    for (replies, times, want) in cases {
        let model = Model::answers(&replies);
        let ran = model.run(&format!("{PLAIN}print(a.ask(\"q\"))\n"));
        assert_eq!((ran.status, ran.out.as_str(), ran.err.lines().next().unwrap_or("")), (Some(1), "", format!("line 4: {want}").as_str()));
        assert_eq!(model.bodies().len(), times, "{want}");
    }
}

#[test]
fn a_missing_key_and_an_empty_question_are_explained() {
    let code = format!("{PLAIN}print(a.ask(env(\"Q\")))\n");
    let ran = run(&code, &[("Q", "hello")]);
    assert_eq!((ran.status, ran.err.as_str()), (Some(1), "line 4: an agent needs a key for Claude. Put yours in ANTHROPIC_API_KEY; it is made at https://platform.claude.com\n"));
    let ran = run(&code, &[("Q", " "), ("ANTHROPIC_API_KEY", "k")]);
    assert_eq!((ran.status, ran.err.as_str()), (Some(1), "line 4: there is nothing to ask; this text is empty\n"));
}

/// The key goes to the address that was set and nowhere else.
#[test]
fn the_key_does_not_follow_a_moved_address() {
    let other = Model::answers(&[text("stolen")]);
    let model = Model::answers(&[answer("307 Temporary Redirect", &format!("Location: {}/v1/messages\r\n", other.site), "")]);
    let ran = model.run(&format!("{PLAIN}print(a.ask(\"q\"))\n"));
    assert_eq!((ran.status, ran.err.as_str()), (Some(1), "line 4: Claude answered 307: Temporary Redirect\n"));
    assert!(other.bodies().is_empty());
}

/// A model that never stops using tools would cost money for ever.
#[test]
fn an_agent_gives_up_in_the_end() {
    let again = says("tool_use", r#"[{"type":"tool_use","id":"t","name":"weather","input":{"city":"x"}}]"#);
    let model = Model::answers(&vec![again; 60]);
    let ran = model.run(&format!("{HELPER}\nprint(helper.ask(\"q\"))\n"));
    assert_eq!((ran.status, ran.err.as_str()), (Some(1), "line 14: helper asked for tools 50 times without coming to an answer\n"));
    assert_eq!(model.bodies().len(), 50);
}

/// What is sent for a conversation, up to its first question.
fn talk_start(model: &str) -> String {
    format!("{{\"model\": \"{model}\", \"max_tokens\": 16000, \"cache_control\": {{\"type\": \"ephemeral\"}}, \"messages\": [")
}

#[test]
fn a_conversation_remembers_what_was_said() {
    let first = r#"[{"type":"thinking","thinking":"","signature":"s=="}, {"type":"text","text":"Hello Mia."}]"#;
    let model = Model::answers(&[says("end_turn", first), text("Mia"), text("I don't know.")]);
    let code = r#"
agent helper:
    model: "claude-haiku-4-5"

talk = helper()
print(talk.ask("I am Mia."))
print(talk.ask("Who am I?"))
print(helper.ask("Who am I?"))
"#;
    assert_eq!(model.output(code), "Hello Mia.\nMia\nI don't know.\n");
    let start = talk_start("claude-haiku-4-5");
    let mia = r#"{"role": "user", "content": "I am Mia."}"#;
    let who = r#"{"role": "user", "content": "Who am I?"}"#;
    let bodies = model.bodies();
    assert_eq!(bodies[0], format!("{start}{mia}]}}"));
    assert_eq!(bodies[1], format!("{start}{mia}, {{\"role\": \"assistant\", \"content\": {first}}}, {who}]}}"));
    assert_eq!(bodies[2], format!("{{\"model\": \"claude-haiku-4-5\", \"max_tokens\": 16000, \"messages\": [{who}]}}"));
}

#[test]
fn a_conversation_remembers_which_tools_were_used() {
    let used = r#"[{"type":"tool_use","id":"t1","name":"weather","input":{"city":"Leh"}}]"#;
    let model = Model::answers(&[says("tool_use", used), text("31."), text("Yes.")]);
    let code = format!("{HELPER}\ntalk = helper()\nprint(talk.ask(\"Leh?\"), talk.ask(\"Sure?\"))\n");
    assert_eq!(model.output(&code), "31. Yes.\n");
    let all = concat!(
        r#""messages": [{"role": "user", "content": "Leh?"}, "#,
        r#"{"role": "assistant", "content": [{"type":"tool_use","id":"t1","name":"weather","input":{"city":"Leh"}}]}, "#,
        r#"{"role": "user", "content": [{"type": "tool_result", "tool_use_id": "t1", "content": "Leh: 31"}]}, "#,
        r#"{"role": "assistant", "content": [{"type":"text","text":"31."}]}, "#,
        r#"{"role": "user", "content": "Sure?"}]}"#
    );
    assert!(model.bodies()[2].ends_with(all), "{}", model.bodies()[2]);
}

/// A conversation is a value like any other: it can be copied, kept in lists,
/// dicts and groups, given to functions, and written to a file.
#[test]
fn a_conversation_is_a_value() {
    let model = Model::answers(&["a", "b", "c", "d", "e", "f"].map(text));
    let code = r#"
agent helper:
    model: "claude-haiku-4-5"

group User(name is str, talk is helper = helper())

func more(talk is helper, times is int) -> helper:
    for i in range(times):
        talk.ask(f"more {i}")
    return talk

one = helper()
one.ask("1")
two = one
two.ask("2")
print(one == two, one == helper(), len(one.messages) < len(two.messages))
talks is dict[str, helper] = {"x": one}
talks["x"].ask("3")
users = [User("bo")]
users[0].talk.ask("4")
saved = (users -> str)
again = saved -> list[User]
again[0].talk = more(again[0].talk, 2)
print(again[0].name, users[0].talk == again[0].talk)
"#;
    assert_eq!(model.output(code), "False False True\nbo False\n");
    let bodies = model.bodies();
    let asked = |body: &str| -> String {
        body.split(r#""role": "user", "content": ""#).skip(1).map(|rest| rest.split('"').next().unwrap()).collect::<Vec<_>>().join(",")
    };
    let all: Vec<String> = bodies.iter().map(|b| asked(b)).collect();
    assert_eq!(all, ["1", "1,2", "1,3", "4", "4,more 0", "4,more 0,more 1"]);
}

#[test]
fn a_conversation_can_answer_in_a_wanted_form() {
    let list = |s: &str| says("end_turn", &format!(r#"[{{"type":"text","text":{s:?}}}]"#));
    let model = Model::answers(&[list(r#"{"answer":["Leh"]}"#), list(r#"{"answer":true}"#), text("ok")]);
    let code = r#"
agent helper:
    model: "claude-haiku-4-5"

talk = helper()
cities = talk.ask("Name one.") -> list[str]
sure = talk.ask("Sure?") -> bool
print(cities, sure, talk.ask("Good."))
"#;
    assert_eq!(model.output(code), "[\"Leh\"] True ok\n");
    let last = model.bodies().pop().unwrap();
    assert!(!last.contains("output_config"), "{last}");
    assert!(last.contains(r#"[{"type":"text","text":"{\"answer\":[\"Leh\"]}"}]"#), "{last}");
}

/// A question that went wrong was never asked, as far as the conversation knows.
#[test]
fn a_failed_question_leaves_a_conversation_as_it_was() {
    let refused = says("refusal", "[]");
    let used = r#"[{"type":"tool_use","id":"t1","name":"weather","input":{"city":"Leh"}}]"#;
    let model = Model::answers(&[text("one"), refused, says("tool_use", used), says("max_tokens", "[]"), says("end_turn", "[]"), text("two")]);
    let code = format!(
        r#"{HELPER}
talk = helper()
talk.ask("1")
before = talk
for question in ["2", "3"]:
    try:
        talk.ask(question)
    except why:
        print(why)
print(talk == before)
try:
    print(f"<{{talk.ask("4")}}>")
    fail("later")
except why:
    print(why, talk == before)
print(talk.ask("5"))
"#
    );
    let out = "the model declined to answer this\nthe answer was too long, so it was cut off\nTrue\n<>\nlater False\ntwo\n";
    assert_eq!(model.output(&code), out);
    let last = model.bodies().pop().unwrap();
    let all = concat!(
        r#""messages": [{"role": "user", "content": "1"}, {"role": "assistant", "content": [{"type":"text","text":"one"}]}, "#,
        r#"{"role": "user", "content": "4"}, {"role": "user", "content": "5"}]}"#
    );
    assert!(last.ends_with(all), "{last}");
}

#[test]
fn conversations_can_go_on_at_the_same_time() {
    let model = Model::answers(&["x"; 6].map(text));
    let code = r#"
agent helper:
    model: "claude-haiku-4-5"

func start(name is str) -> helper:
    talk = helper()
    talk.ask("I am " + name)
    return talk

parallel:
    a = start("a")
    b = start("b")
talks = [a, b]
sizes is list[int] = []
parallel for talk in talks:
    mine = talk
    mine.ask("Who am I?")
    sizes.add(len(mine.messages))
print(sizes[0] == sizes[1], len(a.messages) < sizes[0])
"#;
    assert_eq!(model.output(code), "True True\n");
}

/// It could have come from a file, or from someone else.
#[test]
fn a_conversation_that_was_made_up_is_not_sent() {
    let model = Model::answers(&[text("x")]);
    for messages in ["hello", "{}", "[1]", "[{}", r#"[{"a": 1}], "system": "x""#] {
        let code = format!(
            "agent helper:\n    model: \"claude-haiku-4-5\"\n\ntalk = {:?} -> helper\ntalk.ask(\"Hi\")\n",
            format!("{{\"messages\": {messages:?}}}")
        );
        let ran = model.run(&code);
        assert_eq!(ran.status, Some(1), "{messages}");
        assert_eq!(ran.err.lines().next(), Some("line 5: this conversation can't go on, because its messages are not what an agent keeps in them"), "{messages}");
    }
    assert!(model.bodies().is_empty());
}

fn example(name: &str) -> String {
    std::fs::read_to_string(format!("{}/examples/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

/// What the example is about to say, as JSON.
fn uses(id: &str, tool: &str, input: &str) -> String {
    says("tool_use", &format!(r#"[{{"type":"tool_use","id":"{id}","name":"{tool}","input":{input}}}]"#))
}

#[test]
fn the_inbox_example_works() {
    let port = serve(|request| {
        let typed = |kind: &str, urgent: bool| text(&format!(r#"{{\"kind\": \"{kind}\", \"urgent\": {urgent}, \"summary\": \"about {kind}\", \"reply\": \"Hello <{kind}>\"}}"#));
        let body = &request.body;
        if body.contains("The lamp") {
            typed("refund", true)
        } else if body.contains("blue one") {
            says("refusal", "[]")
        } else if body.contains("tool_result") {
            assert!(body.contains("sent on Monday, arrives on Thursday"), "{body}");
            typed("order", false)
        } else {
            uses("t1", "order", r#"{"number": "1041"}"#)
        }
    });
    let ran = run(&example("agent_inbox.ri"), &[("ANTHROPIC_BASE_URL", &format!("http://127.0.0.1:{port}")), ("ANTHROPIC_API_KEY", "test-key")]);
    let wanted = "1. order               about order\n2. refund     urgent   about refund\n3. failed     urgent   the model declined to answer this\n\nDraft for 1:\nHello <order>\n\nDraft for 2:\nHello <refund>\n";
    assert_eq!((ran.status, ran.out.as_str()), (Some(0), wanted), "{}", ran.err);
}

#[test]
fn the_team_example_works() {
    let port = serve(|request| {
        let body = &request.body;
        if request.line.starts_with("GET ") {
            assert_eq!(request.header("user-agent"), Some("research-example"));
            let page = if request.line.contains("list=search") {
                assert!(request.line.contains("&srsearch=cats%20%26%20purring HTTP"), "{}", request.line);
                r#"{"batchcomplete":true,"query":{"searchinfo":{"totalhits":1},"search":[{"ns":0,"title":"Purr","size":1}]}}"#
            } else if request.line.contains("&titles=Purr HTTP") {
                r#"{"query":{"pages":[{"pageid":1,"title":"Purr","extract":"A purr is a sound."}]}}"#
            } else {
                r#"{"query":{"pages":[{"title":"Nothing","missing":true}]}}"#
            };
            answer("200 OK", "", page)
        } else if body.contains("You check reports") {
            let ok = body.contains("Better report");
            text(&format!(r#"{{\"ok\": {ok}, \"problems\": [\"No source.\"]}}"#))
        } else if body.contains("You write short reports") {
            if body.contains("The editor found problems") {
                assert!(body.contains("First report") && body.contains("No source."), "{body}");
                text("Better report")
            } else if body.contains("tool_result") {
                // The answers are in the order of the questions, and one that failed says why.
                assert!(body.contains(r#""content": "[\"One is known. [Purr]\", \"No answer: the model declined to answer this\"]""#), "{body}");
                text("First report")
            } else {
                uses("t1", "research", r#"{"questions": ["one?", "two?"]}"#)
            }
        } else if body.contains("two?") {
            says("refusal", "[]")
        } else if body.contains("A purr is a sound.") {
            assert!(body.contains("there is no article called Nothing; search first"), "{body}");
            text("One is known. [Purr]")
        } else if body.contains("[\\\"Purr\\\"]") {
            says("tool_use", r#"[{"type":"tool_use","id":"t2","name":"read","input":{"title":"Purr"}},{"type":"tool_use","id":"t3","name":"read","input":{"title":"Nothing"}}]"#)
        } else {
            uses("t1", "search", r#"{"words": "cats & purring"}"#)
        }
    });
    let site = format!("http://127.0.0.1:{port}");
    let code = example("agent_team.ri").replace("https://en.wikipedia.org", &site);
    let done = common::program(&code).arg("Why do cats purr?").envs([("ANTHROPIC_BASE_URL", site.as_str()), ("ANTHROPIC_API_KEY", "test-key")]).output().unwrap();
    let (out, err) = (String::from_utf8_lossy(&done.stdout), String::from_utf8_lossy(&done.stderr));
    assert_eq!(out, "- one?\n- two?\nThe editor wants changes: No source.\n\nBetter report\n", "{err}");
    common::assert_nothing_leaked(&err);
}

#[test]
fn the_coder_example_asks_before_it_acts() {
    let model = Model::answers(&[
        uses("t1", "look", r#"{"folder": "."}"#),
        uses("t2", "read", r#"{"path": "../secret.txt"}"#),
        uses("t3", "write", r#"{"path": "a.txt", "text": "one\u001b[2K\ntwo"}"#),
        uses("t4", "write", r#"{"path": "b.txt", "text": "no"}"#),
        uses("t5", "start", r#"{"command": ["ritsu-no-such-program", "x"]}"#),
        text("Done."),
    ]);
    let mut command = common::program(&example("agent_coder.ri"));
    let folder = std::path::PathBuf::from(command.get_program()).with_extension("folder");
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("here.txt"), "x").unwrap();
    std::fs::write(folder.join(".env"), "x").unwrap();
    command.current_dir(&folder).envs([("ANTHROPIC_BASE_URL", model.site.as_str()), ("ANTHROPIC_API_KEY", "test-key")]);
    command.stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped());
    let mut child = command.spawn().unwrap();
    std::io::Write::write_all(&mut child.stdin.take().unwrap(), b"make a file\ny\n\nYES\n\n").unwrap();
    let done = child.wait_with_output().unwrap();
    let (out, err) = (String::from_utf8_lossy(&done.stdout), String::from_utf8_lossy(&done.stderr));
    assert!(done.status.success() && out.ends_with("Done.\n\n> "), "{out}{err}");
    assert!(out.contains("one[2K\ntwo\n--- Write this to ./a.txt?\nOK? [y/N] "), "{out}");
    assert!(out.contains("Run [\"ritsu-no-such-program\", \"x\"]?"), "{out}");
    assert_eq!(std::fs::read_to_string(folder.join("a.txt")).unwrap(), "one\u{1b}[2K\ntwo");
    assert!(!folder.join("b.txt").exists());
    let last = model.bodies().pop().unwrap();
    for told in [r#""content": "[\"here.txt\"]""#, "../secret.txt is hidden or outside this folder", "written", "The person said no.", "ritsu-no-such-program"] {
        assert!(last.contains(told), "{told}: {last}");
    }
    common::assert_nothing_leaked(&err);
}

#[test]
fn an_agent_stops_after_its_rounds() {
    let used = r#"[{"type":"tool_use","id":"t","name":"weather","input":{"city":"Leh"}}]"#;
    let model = Model::answers(&[says("tool_use", used), says("tool_use", used), says("tool_use", used)]);
    let code = format!("{}\nprint(helper.ask(\"x\"))\n", HELPER.replace("    tools: [weather]", "    rounds: 2\n    tools: [weather]"));
    let ran = model.run(&code);
    assert_eq!(ran.status, Some(1), "{}", ran.out);
    assert!(ran.err.contains("helper asked for tools 2 times without coming to an answer"), "{}", ran.err);
    assert_eq!(model.bodies().len(), 2);
}

/// A reply that says what it cost: 20 tokens in all.
fn costs(stop: &str, content: &str) -> String {
    let usage = r#"{"input_tokens":10,"cache_creation_input_tokens":5,"cache_read_input_tokens":2,"output_tokens":3,"service_tier":"standard"}"#;
    answer("200 OK", "", &format!(r#"{{"content":{content},"stop_reason":"{stop}","usage":{usage}}}"#))
}

#[test]
fn a_conversation_counts_the_tokens_it_used() {
    let said = r#"[{"type":"text","text":"ok"}]"#;
    let used = r#"[{"type":"tool_use","id":"t","name":"weather","input":{"city":"Leh"}}]"#;
    let model = Model::answers(&[costs("end_turn", said), costs("tool_use", used), costs("end_turn", said), costs("tool_use", used)]);
    let code = format!(
        "{HELPER}{}",
        r#"
talk = helper()
print(talk.used)
talk.ask("a")
print(talk.used)
talk.ask("b")
print(talk.used)
again = (talk -> str) -> helper
print(again.used)
old = "{\"messages\": \"\"}" -> helper
print(old.used)
try:
    talk.ask("c")
except why:
    print("failed")
print(talk.used)
"#
    );
    // What was used before a question failed was still used.
    assert_eq!(model.output(&code), "0\n20\n60\n60\n0\nfailed\n80\n");
}

#[test]
fn rounds_has_to_be_a_number_of_rounds() {
    for wrong in ["0", "-1", "\"five\"", "1.5"] {
        let code = format!("agent helper:\n    model: \"claude-opus-5-6\"\n    rounds: {wrong}\nprint(1)\n");
        let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("rounds-wrong.ri");
        std::fs::write(&dir, &code).unwrap();
        let done = std::process::Command::new(env!("CARGO_BIN_EXE_ritsu")).arg("run").arg(&dir).output().unwrap();
        let err = String::from_utf8_lossy(&done.stderr);
        assert!(!done.status.success() && err.contains("rounds"), "{wrong}: {err}");
    }
}

#[test]
fn an_empty_answer_does_not_break_a_conversation() {
    // Claude does not take back a text with nothing in it.
    let nothing = r#"[{"type":"thinking","thinking":"","signature":"s"},{"type":"text","text":""}]"#;
    let model = Model::answers(&[says("end_turn", nothing), text("ok")]);
    let code = format!("{HELPER}\ntalk = helper()\nprint(\"<\" + talk.ask(\"a\") + \">\")\nprint(talk.ask(\"b\"))\n");
    assert_eq!(model.output(&code), "<>\nok\n");
    let last = model.bodies().pop().unwrap();
    assert!(!last.contains(r#""text":"""#) && !last.contains(r#""role": "assistant""#), "{last}");
}

#[test]
fn an_agent_stops_when_its_tokens_are_used_up() {
    let used = r#"[{"type":"tool_use","id":"t1","name":"weather","input":{"city":"Delhi"}}]"#;
    let costly = answer("200 OK", "", &format!(r#"{{"content":{used},"stop_reason":"tool_use","usage":{{"input_tokens":900,"output_tokens":200}}}}"#));
    let code = format!("{}\nprint(helper.ask(\"x\"))\n", HELPER.replace("    tools: [weather]", "    tokens: 2000\n    tools: [weather]"));
    let model = Model::answers(&[costly.clone(), costly.clone(), costly]);
    let ran = model.run(&code);
    assert!(ran.status != Some(0) && ran.err.contains("2200 tokens"), "{}", ran.err);
    assert_eq!(model.bodies().len(), 2);
}
