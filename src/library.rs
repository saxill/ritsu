//! The functions that come with the language and need nothing special from the
//! checker: what they take, what they give back, and the runtime function that
//! does the work.

use crate::ast::{ExprKind, Type};

/// Names that hold functions. Most of "http" is looked after in check.rs.
pub const MODULES: &[&str] = &["http", "file", "math", "random", "time", "sqlite"];

pub struct Function {
    pub params: Vec<(String, Type)>,
    pub defaults: Vec<Option<ExprKind>>,
    pub returns: Type,
    pub runtime: &'static str,
    /// Whether it is told the line, to stop the program there.
    pub can_fail: bool,
}

/// What can be used from one of the modules, for messages.
pub fn names(module: &str) -> &'static [&'static str] {
    match module {
        "file" => &["read", "write", "replace", "append", "exists", "list", "real", "size", "delete", "make_folder"],
        "sqlite" => &["query", "run", "together"],
        "math" => &["sqrt", "floor", "ceil", "sin", "cos", "tan", "asin", "acos", "atan", "atan2", "log", "log2", "log10", "exp", "pi", "e"],
        "random" => &["int", "float", "pick", "shuffle", "seed"],
        "time" => &["now", "sleep", "text"],
        _ => &[
            "get", "once", "post", "request", "stop", "redirect", "file", "header", "cookie", "body", "set_header", "set_cookie", "set_status",
        ],
    }
}

pub fn constant(module: &str, name: &str) -> Option<f64> {
    match (module, name) {
        ("math", "pi") => Some(std::f64::consts::PI),
        ("math", "e") => Some(std::f64::consts::E),
        _ => None,
    }
}

/// `module` is "" for functions with just a name.
pub fn find(module: &str, name: &str) -> Option<Function> {
    use Type::{Bool, Float, Int, Nothing, Str};
    let texts = || Type::list(Str);
    let made = |params: &[(&str, Type)], returns, runtime, can_fail| {
        let params: Vec<(String, Type)> = params.iter().map(|(name, ty)| (name.to_string(), ty.clone())).collect();
        Some(Function { defaults: vec![None; params.len()], params, returns, runtime, can_fail })
    };
    let path = ("path", Str);
    let mut found = match (module, name) {
        ("", "input") => made(&[("prompt", Str)], Str, "rt_input", true),
        ("", "ord") => made(&[("letter", Str)], Int, "rt_ord", true),
        ("", "chr") => made(&[("number", Int)], Str, "rt_chr", true),
        ("", "args") => made(&[], texts(), "rt_args", false),
        ("", "run") => {
            let done = Type::Group(vec![("status".into(), Int), ("out".into(), Str), ("err".into(), Str)]);
            made(&[("command", texts()), ("input", Str), ("seconds", Float), ("keep", Int)], done, "rt_run", true)
        }
        ("file", "read") => made(&[path], Str, "rt_file_read", true),
        ("file", "write") => made(&[path, ("text", Str)], Nothing, "rt_file_write", true),
        // A new file in place of the name: what else the old one was called keeps it.
        ("file", "replace") => made(&[path, ("text", Str)], Nothing, "rt_file_replace", true),
        ("file", "append") => made(&[path, ("text", Str)], Nothing, "rt_file_append", true),
        ("file", "exists") => made(&[path], Bool, "rt_file_exists", false),
        ("file", "list") => made(&[path], texts(), "rt_file_list", true),
        ("file", "real") => made(&[path], Str, "rt_file_real", true),
        // -1 if there is something there that is not an ordinary file.
        ("file", "size") => made(&[path], Int, "rt_file_size", true),
        ("file", "delete") => made(&[path], Nothing, "rt_file_delete", true),
        ("file", "make_folder") => made(&[path], Nothing, "rt_file_make_folder", true),
        // What a page can ask about a visitor, and say besides what it shows.
        // One request that does not follow when the answer points elsewhere.
        ("http", "once") => {
            let answer = Type::Group(vec![("status".into(), Int), ("body".into(), Str), ("location".into(), Str), ("cut".into(), Bool)]);
            made(&[("url", Str), ("headers", texts()), ("most", Int)], answer, "rt_http_once", true)
        }
        ("http", "redirect") => made(&[("url", Str)], Nothing, "rt_web_redirect", true),
        ("http", "file") => made(&[("folder", Str), ("name", Str)], Nothing, "rt_web_file", true),
        ("http", "header") => made(&[("name", Str)], Str, "rt_web_header", true),
        ("http", "cookie") => made(&[("name", Str)], Str, "rt_web_cookie", true),
        ("http", "body") => made(&[], Str, "rt_web_body", true),
        ("http", "set_header") => made(&[("name", Str), ("value", Str)], Nothing, "rt_web_set_header", true),
        ("http", "set_cookie") => made(&[("name", Str), ("value", Str), ("days", Float)], Nothing, "rt_web_set_cookie", true),
        ("http", "set_status") => made(&[("status", Int)], Nothing, "rt_web_set_status", true),
        // The rows of a question, as JSON.
        ("sqlite", "query") => made(&[path, ("sql", Str), ("values", texts())], Str, "rt_sqlite_query", true),
        ("sqlite", "run") => made(&[path, ("sql", Str), ("values", texts())], Int, "rt_sqlite_run", true),
        ("sqlite", "together") => {
            made(&[path, ("statements", texts()), ("values", Type::list(texts()))], Int, "rt_sqlite_together", true)
        }
        ("math", "floor") => made(&[("x", Float)], Int, "rt_math_floor", true),
        ("math", "ceil") => made(&[("x", Float)], Int, "rt_math_ceil", true),
        ("math", "atan2") => made(&[("y", Float), ("x", Float)], Float, "rt_math_atan2", false),
        ("math", _) => {
            let (runtime, can_fail) = match name {
                "sqrt" => ("rt_math_sqrt", true),
                "sin" => ("rt_math_sin", false),
                "cos" => ("rt_math_cos", false),
                "tan" => ("rt_math_tan", false),
                "asin" => ("rt_math_asin", true),
                "acos" => ("rt_math_acos", true),
                "atan" => ("rt_math_atan", false),
                "log" => ("rt_math_log", true),
                "log2" => ("rt_math_log2", true),
                "log10" => ("rt_math_log10", true),
                "exp" => ("rt_math_exp", false),
                _ => return None,
            };
            made(&[("x", Float)], Float, runtime, can_fail)
        }
        ("random", "int") => made(&[("low", Int), ("high", Int)], Int, "rt_random_int", true),
        ("random", "float") => made(&[], Float, "rt_random_float", false),
        ("random", "seed") => made(&[("number", Int)], Nothing, "rt_random_seed", false),
        ("time", "now") => made(&[], Float, "rt_time_now", false),
        ("time", "sleep") => made(&[("seconds", Float)], Nothing, "rt_time_sleep", true),
        ("time", "text") => made(&[("moment", Float)], Str, "rt_time_text", true),
        _ => None,
    }?;
    // Inputs that can be left out.
    match (module, name) {
        ("", "input") => found.defaults[0] = Some(ExprKind::Str(String::new())),
        ("", "run") => {
            found.defaults[1] = Some(ExprKind::Str(String::new()));
            found.defaults[2] = Some(ExprKind::Float(0.0));
            found.defaults[3] = Some(ExprKind::Int(0));
        }
        ("http", "once") => found.defaults[2] = Some(ExprKind::Int(0)),
        ("sqlite", "query" | "run") => found.defaults[2] = Some(ExprKind::List(Vec::new())),
        ("http", "set_cookie") => found.defaults[2] = Some(ExprKind::Float(0.0)),
        _ => {}
    }
    Some(found)
}
