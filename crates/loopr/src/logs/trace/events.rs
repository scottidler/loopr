//! The words for each kind of trace line.

use serde_json::Value;
use telemetry::digest::cost::{cost_micros, format_dollars, rate_for};

/// The tool of the one question to the Director about a failed repair. Its line has a name
/// of its own, and its cost.
const DIRECTION_TOOL: &str = "direct_repair";

/// Longest text from a reply, a command or an error that goes on one line.
const ONE_LINE_CHARS: usize = 160;

/// `text` as one line of limited length. `--full` shows it whole.
pub(super) fn one_line(text: &str) -> String {
    let joined: String = text
        .split(|c: char| c.is_whitespace() || c.is_control())
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    match joined.char_indices().nth(ONE_LINE_CHARS) {
        Some((end, _)) => format!("{}...", &joined[..end]),
        None => joined,
    }
}

/// A value as one line: a string without quotes.
fn text_of(value: &Value) -> String {
    match value.as_str() {
        Some(text) => one_line(text),
        None => one_line(&value.to_string()),
    }
}

fn seconds(ms: u64) -> String {
    format!("{:.1}s", ms as f64 / 1000.0)
}

fn short(sha: &Value) -> &str {
    let sha = sha.as_str().unwrap_or("unknown");
    sha.get(..8).unwrap_or(sha)
}

/// One model call, from its request and its reply line.
pub(super) fn call(request: Option<&Value>, reply: Option<&Value>) -> String {
    let model = request
        .and_then(|r| r["body"]["model"].as_str())
        .or_else(|| reply.and_then(|r| r["body"]["model"].as_str()))
        .unwrap_or("unknown model");
    let is_direction = request.is_some_and(|r| r["body"]["tools"][0]["name"] == DIRECTION_TOOL);
    let name = match is_direction {
        true => format!("{model} {DIRECTION_TOOL}"),
        false => model.to_string(),
    };
    let Some(reply) = reply else {
        return format!("call {name}: NO REPLY");
    };
    let error = text_of(&reply["error"]);
    let stop_reason = reply["stop_reason"].as_str();
    // A stream can break after the event that holds the stop reason, so a reply
    // that failed says so whatever its stop reason is.
    let what = if matches!(reply["outcome"].as_str(), Some("ok" | "truncated")) {
        match stop_reason {
            Some("max_tokens") => "REPLY CUT OFF at the output limit".to_string(),
            Some("model_context_window_exceeded") => "REPLY CUT OFF, the context window is full".to_string(),
            Some("refusal") => "THE MODEL REFUSED".to_string(),
            other => format!("ok, {}", other.unwrap_or("no stop reason")),
        }
    } else {
        let status = reply["status"]
            .as_u64()
            .map_or_else(|| "no HTTP status".to_string(), |s| format!("HTTP {s}"));
        format!("FAILED ({}, {status}): {error}", text_of(&reply["outcome"]))
    };

    let mut numbers = Vec::new();
    let usage = &reply["body"]["usage"];
    if let (Some(input), Some(output)) = (usage["input_tokens"].as_u64(), usage["output_tokens"].as_u64()) {
        let cached: u64 = ["cache_creation_input_tokens", "cache_read_input_tokens"]
            .iter()
            .filter_map(|key| usage[*key].as_u64())
            .sum();
        let cached = match cached {
            0 => String::new(),
            n => format!(" +{n} cached"),
        };
        numbers.push(format!("in {input}{cached} out {output} tokens"));
    }
    if let Some(ms) = reply["latency_ms"].as_u64() {
        numbers.push(seconds(ms));
    }
    if is_direction {
        numbers.push(cost(reply["body"]["model"].as_str().unwrap_or(model), usage));
    }
    format!("call {name}: {what}  ({})", numbers.join(", "))
}

/// What the tokens of one reply cost.
fn cost(model: &str, usage: &Value) -> String {
    if rate_for(model).is_none() {
        return "no price known".to_string();
    }
    let tokens = |key: &str| usage[key].as_u64().unwrap_or(0);
    format_dollars(cost_micros(
        model,
        tokens("input_tokens"),
        tokens("output_tokens"),
        tokens("cache_creation_input_tokens"),
        tokens("cache_read_input_tokens"),
    ))
}

/// A change to the plan under the end of its stage, as `loopr show` has it.
fn amendment(shown: &Value) -> Vec<String> {
    if shown.is_null() {
        return Vec::new();
    }
    let by = text_of(&shown["by"]);
    let mut lines = vec![format!(
        "change {} by {by}: {}",
        shown["number"],
        text_of(&shown["state"])
    )];
    for change in shown["changes"].as_array().into_iter().flatten() {
        lines.push(format!("  [{}] was: {}", change["item"], text_of(&change["was"])));
        lines.push(format!("  [{}] now: {}", change["item"], text_of(&change["now"])));
    }
    lines.push(format!("  proof: {}", text_of(&shown["proof"])));
    let checks = shown["checks"].as_array().into_iter().flatten();
    lines.extend(checks.map(|check| format!("  {}", text_of(check))));
    lines
}

/// The answers of the Director under the end of the two stages that change them, and a change
/// to the plan under its own. The data
/// is the audit as `loopr show` has it.
pub(super) fn answers(data: &Value) -> Vec<String> {
    if data["event"] == "output" && data["stage"] == "amend-plan" {
        return amendment(&data["output"]["amendment"]);
    }
    let changes_them = matches!(data["stage"].as_str(), Some("direct-repair" | "order-repair"));
    if data["event"] != "output" || !changes_them {
        return Vec::new();
    }
    let answers = data["output"]["audit"]["directions"].as_array();
    let mut lines = Vec::new();
    for answer in answers.map(Vec::as_slice).unwrap_or_default() {
        let work = answer["work"]
            .as_str()
            .map_or_else(String::new, |work| format!(", by the Work {}", one_line(work)));
        lines.push(format!(
            "answer {}: {}{work}",
            answer["number"],
            text_of(&answer["decided"])
        ));
        for (key, label) in [("cause", "cause"), ("guidance", "guidance"), ("question", "question")] {
            if !answer[key].is_null() {
                lines.push(format!("  {label}: {}", text_of(&answer[key])));
            }
        }
        for change in answer["changes"].as_array().into_iter().flatten() {
            lines.push(format!(
                "  new text of [{}]: {}",
                change["item"],
                text_of(&change["text"])
            ));
        }
        if !answer["proof"].is_null() {
            lines.push(format!("  proof: {}", text_of(&answer["proof"])));
        }
    }
    lines
}

/// One `stage` line. `took` is known for an output line with an input line.
pub(super) fn stage(data: &Value, took: Option<u64>, unended: bool) -> String {
    let mut name = data["stage"].as_str().unwrap_or("unknown").to_string();
    if let Some(number) = data["try"].as_u64() {
        name.push_str(&format!(" (try {number})"));
    }
    if data["event"] == "input" {
        let end = if unended { ", NO END RECORDED" } else { "" };
        return format!("stage {name} started{end}");
    }
    let took = took.map_or_else(String::new, |ms| format!("  ({})", seconds(ms)));
    let error = text_of(&data["error"]);
    let ended = match data["outcome"].as_str() {
        Some("ok") => return format!("stage {name} ok{}{took}", result_of(&data["output"])),
        Some("panic") => "PANICKED",
        Some("stopped") => "STOPPED",
        _ => "FAILED",
    };
    format!("STAGE {name} {ended}: {error}{took}")
}

/// What a stage that went well came to, in a few words.
fn result_of(output: &Value) -> String {
    let words = if let Some(works) = output["works"].as_array() {
        format!("{} Works", works.len())
    } else if let Some(id) = output["bundle"]["id"].as_str() {
        format!("Bundle {id}")
    } else if let Some(verdict) = output["verdict"]["kind"].as_str() {
        verdict.to_string()
    } else if let Some(actions) = output["actions"].as_array() {
        actions
            .iter()
            .map(|a| a["action"].as_str().unwrap_or("unknown"))
            .collect::<Vec<_>>()
            .join(", ")
    } else if let Some(verdict) = output["audit"]["verdict"].as_str() {
        one_line(verdict)
    } else if output["goal_done"] == true {
        "the goal is done".to_string()
    } else if output["plan_inactive"] == true {
        "nothing, because the Plan is not active".to_string()
    } else if output["shutting_down"] == true {
        "no model call, because the daemon ends".to_string()
    } else if let Some(id) = output["tick"]["id"].as_str() {
        format!("Tick {id}")
    } else {
        return String::new();
    };
    format!(": {words}")
}

/// One executed check of the reviewer.
pub(super) fn check(data: &Value) -> String {
    let command = text_of(&data["command"]);
    let took = data["duration_ms"].as_u64().map(seconds).unwrap_or_default();
    let file = data["output_file"]
        .as_str()
        .map_or_else(String::new, |f| format!(", whole output in {f}"));
    if !data["environment_error"].is_null() {
        let error = text_of(&data["environment_error"]);
        return format!("CHECK GAVE NO VERDICT `{command}`: {error}  ({took}{file})");
    }
    if let Some(why) = data["overruled"].as_str() {
        return format!(
            "check `{command}`: not run, overruled by the operator: {}",
            one_line(why)
        );
    }
    match data["exit_code"].as_i64() {
        Some(0) => format!("check `{command}`: ok  ({took}{file})"),
        code => {
            let code = code.map_or_else(|| "unknown".to_string(), |c| c.to_string());
            format!("CHECK FAILED `{command}`: exit {code}  ({took}{file})")
        }
    }
}

/// One run of the checks on code that was broken on purpose. A failed check is
/// what a good test gives here, so only a weak test is in capital letters.
pub(super) fn broken(data: &Value) -> (String, Vec<String>) {
    let test = text_of(&data["test"]);
    let file = text_of(&data["file"]);
    let took = data["duration_ms"].as_u64().map(seconds).unwrap_or_default();
    let what = match data["outcome"].as_str() {
        Some("caught") => format!("break of `{file}`: `{test}` failed, as wanted  ({took})"),
        Some("weak") => format!("break of `{file}`: WEAK TEST `{test}`, every check passed  ({took})"),
        _ => format!(
            "break of `{file}`: unclear for `{test}`: {}  ({took})",
            text_of(&data["reason"])
        ),
    };
    let checks = data["checks"].as_array().map(Vec::as_slice).unwrap_or_default();
    let under = checks
        .iter()
        .map(|check| {
            let command = text_of(&check["command"]);
            let end = match (check["environment_error"].is_null(), check["exit_code"].as_i64()) {
                (false, _) => format!("no verdict: {}", text_of(&check["environment_error"])),
                (true, Some(code)) => format!("exit {code}"),
                (true, None) => "exit unknown".to_string(),
            };
            let file = check["output_file"]
                .as_str()
                .map_or_else(String::new, |f| format!(", whole output in {f}"));
            format!("`{command}`: {end}{file}")
        })
        .collect();
    (what, under)
}

/// One action of the implementer.
pub(super) fn tool(data: &Value) -> String {
    let action = &data["action"];
    let input = &action["input"];
    let what = match action["type"].as_str() {
        Some("run_tool") => {
            let tool = action["tool"].as_str().unwrap_or("unknown");
            let files = input["files"].as_array().map(|files| {
                let paths = files.iter().map(|file| text_of(&file["path"]));
                paths.collect::<Vec<_>>().join(" ")
            });
            let target = ["path", "command", "pattern"]
                .iter()
                .find(|key| input[**key].is_string())
                .map_or_else(|| files.unwrap_or_else(|| text_of(input)), |key| text_of(&input[*key]));
            format!("{tool} {target}")
        }
        Some("commit_changes") => format!("commit_changes \"{}\"", text_of(&action["message"])),
        other => other.unwrap_or("unknown action").to_string(),
    };
    let output = &data["output"];
    let result = match data["result"].as_str() {
        Some("tool_output") if output["timed_out"] == true => "TIMED OUT".to_string(),
        Some("tool_output") => match output["exit_code"].as_i64() {
            Some(code) if code != 0 => format!("exit {code}"),
            _ => "ok".to_string(),
        },
        Some("committed") => format!("committed {}", short(&output["sha"])),
        Some("nothing_to_commit") => "nothing to commit".to_string(),
        Some("bundle_created") => "Bundle created".to_string(),
        Some("done") => "done".to_string(),
        Some("files_answered") => files_answered(&output["requests"]),
        Some("need_help") => format!("NEEDS HELP: {}", text_of(output)),
        Some("dispatch_error") => format!("FAILED: {}", text_of(output)),
        _ => format!("ERROR: {}", text_of(output)),
    };
    let took = data["duration_ms"].as_u64().map(seconds).unwrap_or_default();
    format!("tool {what}: {result}  ({took})")
}

/// The answers to a request for files. A question for the operator stops the Plan.
fn files_answered(requests: &Value) -> String {
    let requests = requests.as_array().map(Vec::as_slice).unwrap_or_default();
    let answers = requests.iter().map(|request| {
        // Code allows nothing else, see `FileRequest::is_new_file`.
        if request["answer"] == "allow" && request["answered_by"] == "code" {
            return format!("{} is new and on the list now", text_of(&request["path"]));
        }
        let answer = match request["answer"].as_str() {
            Some("allow") => "allowed",
            Some("refuse") => "refused",
            Some("ask") => "ASKS THE OPERATOR",
            _ => "unknown",
        };
        format!(
            "{} {answer} by {}: {}",
            text_of(&request["path"]),
            text_of(&request["answered_by"]),
            text_of(&request["answer_text"])
        )
    });
    let answers: Vec<String> = answers.collect();
    if answers.is_empty() { "nothing new".to_string() } else { answers.join("; ") }
}

/// The names in a list of strings, all of them.
fn names(list: &Value) -> Option<String> {
    let names: Vec<&str> = list.as_array()?.iter().filter_map(Value::as_str).collect();
    (!names.is_empty()).then(|| names.join(", "))
}

/// The file lists of a turn or an attempt, one line per list that names one.
fn files(data: &Value) -> Vec<String> {
    let matched = if data["matched_partial"] == true {
        "matched (partial list)"
    } else {
        "matched"
    };
    let mut lines: Vec<String> = [
        ("read", "read"),
        ("matched", matched),
        ("changed", "changed"),
        ("created", "created"),
        ("deleted", "deleted"),
    ]
    .iter()
    .filter_map(|(key, label)| names(&data[*key]).map(|names| format!("{label}: {names}")))
    .collect();
    if data["matched_partial"] == true && names(&data["matched"]).is_none() {
        lines.push(format!("{matched}: none could be read"));
    }
    if !data["error"].is_null() {
        lines.push(format!("FILES CHANGED UNKNOWN: {}", text_of(&data["error"])));
    }
    lines
}

pub(super) fn turn(data: &Value) -> (String, Vec<String>) {
    let under = files(data);
    let what = if under.is_empty() { "turn ended, no files" } else { "turn ended" };
    (what.to_string(), under)
}

pub(super) fn attempt(data: &Value) -> (String, Vec<String>) {
    let reason = text_of(&data["reason"]);
    let what = match data["outcome"].as_str() {
        Some("bundle") => "attempt ended with a Bundle".to_string(),
        Some("panic") => format!("ATTEMPT PANICKED: {reason}"),
        _ => format!("ATTEMPT FAILED: {reason}"),
    };
    let mut under = files(data);
    under.push(format!(
        "branch: {}, base {}, head {}",
        data["branch"].as_str().unwrap_or("unknown"),
        short(&data["base_commit"]),
        short(&data["head_commit"]),
    ));
    if let Some(left_out) = names(&data["left_out"]) {
        under.push(format!("left out of the commit: {left_out}"));
    }
    if !data["not_kept"].is_null() {
        under.push(format!("EDITS NOT KEPT: {}", text_of(&data["not_kept"])));
    }
    if data["large_files"].as_array().is_some_and(|l| !l.is_empty()) {
        under.push(format!(
            "too large for the patch: {}",
            one_line(&data["large_files"].to_string())
        ));
    }
    if let Some(not_utf8) = names(&data["not_utf8"]) {
        under.push(format!("not in the patch, not UTF-8: {not_utf8}"));
    }
    if !data["patch_error"].is_null() {
        under.push(format!("NO PATCH: {}", text_of(&data["patch_error"])));
    }
    (what, under)
}
