//! `loopr logs trace`: what one run did, read from its `trace.jsonl`.
//!
//! The timeline has one line per event, for someone who does not know the
//! code. What went wrong is in capital letters. [`render`] is a pure function
//! of the lines, so a test reaches it without a terminal.

use std::collections::{HashMap, HashSet};
use std::io::{self, Write};
use std::path::Path;

use chrono::{DateTime, FixedOffset, Local, Offset};
use serde_json::Value;
use telemetry::TraceEntry;

use crate::error::LooprError;
use crate::output::Format;

mod events;
mod whole;

/// Where the file lists and, with `--full`, the data of a line start.
const UNDER: &str = "          ";

/// `loopr logs trace`. [`Format::Text`], the default on a terminal, prints the
/// timeline. [`Format::Json`], the default in a pipe, prints the lines of the
/// trace as they are, and [`Format::Yaml`] one YAML document per line.
#[tracing::instrument(
    name = "client.logs_trace",
    level = "info",
    skip_all,
    fields(target = %target.display(), run, work, attempt, full, subcommand = "logs-trace"),
    err,
)]
pub fn handle_trace(
    target: &Path,
    run: Option<&str>,
    work: Option<&str>,
    attempt: Option<u32>,
    full: bool,
    format: Option<Format>,
) -> Result<(), LooprError> {
    let query_error = |e: telemetry::QueryError| LooprError::LogsQuery(e.to_string());
    let path = telemetry::find_trace(target, run).map_err(query_error)?;
    let mut entries = telemetry::read_trace(&path).map_err(query_error)?;
    entries.retain(|e| e.matches(work, attempt));

    let mut out = io::stdout().lock();
    let written = match Format::resolve_text(format) {
        format @ (Format::Json | Format::Yaml) => write_lines(&mut out, &path, &entries, format),
        Format::Text => {
            let offset = Local::now().offset().fix();
            writeln!(out, "trace: {}", path.display()).and_then(|()| match work {
                Some(work) if entries.is_empty() => match attempt {
                    Some(attempt) => writeln!(out, "no lines for attempt {attempt} of Work {work}"),
                    None => writeln!(out, "no lines for Work {work}"),
                },
                _ => out.write_all(render(&entries, full, offset).as_bytes()),
            })
        }
    };
    match written {
        // The reader of the pipe has seen enough.
        Err(e) if e.kind() != io::ErrorKind::BrokenPipe => Err(LooprError::ClientIo(format!("write the trace: {e}"))),
        _ => Ok(()),
    }
}

/// The lines as they are in the file, or as YAML documents. A broken one is named on stderr, so that
/// what is on stdout can still be parsed.
fn write_lines(out: &mut impl Write, path: &Path, entries: &[TraceEntry], format: Format) -> io::Result<()> {
    for entry in entries {
        match &entry.line {
            Ok(line) if format == Format::Yaml => {
                let yaml = serde_yaml::to_string(line).map_err(io::Error::other)?;
                write!(out, "---\n{yaml}")?;
            }
            Ok(_) => {
                out.write_all(&entry.raw)?;
                out.write_all(b"\n")?;
            }
            Err(e) => eprintln!("{}: line {} is broken and left out: {e}", path.display(), entry.number),
        }
    }
    Ok(())
}

/// The timeline: one line per event, the files of a turn or an attempt under
/// it, and with `full` the whole data of the line. `offset` is the time zone
/// of the first column.
pub fn render(entries: &[TraceEntry], full: bool, offset: FixedOffset) -> String {
    let timeline = Timeline::new(entries);
    let mut out = String::new();
    for (at, entry) in entries.iter().enumerate() {
        match &entry.line {
            Ok(line) => timeline.event(&mut out, at, line, full, offset),
            Err(e) => {
                out.push_str(&format!(
                    "line {}: BROKEN TRACE LINE, not read: {}\n",
                    entry.number,
                    events::one_line(e)
                ));
            }
        }
    }
    out
}

/// What a line needs to know about other lines.
struct Timeline<'a> {
    /// The reply line of each call, by the number of the call.
    replies: HashMap<u64, &'a Value>,
    requests: HashSet<u64>,
    /// Position of each `stage` input line that has no output line.
    unended: HashSet<usize>,
    /// The `ts` of the input line, by position of the output line.
    started: HashMap<usize, u64>,
    work_width: usize,
}

impl<'a> Timeline<'a> {
    fn new(entries: &'a [TraceEntry]) -> Self {
        let mut replies = HashMap::new();
        let mut requests = HashSet::new();
        let mut open: HashMap<String, Vec<(usize, u64)>> = HashMap::new();
        let mut started = HashMap::new();
        let mut work_width = 1;
        for (at, entry) in entries.iter().enumerate() {
            let Ok(line) = &entry.line else { continue };
            work_width = work_width.max(line["work"].as_str().map_or(0, |w| w.chars().count()));
            let data = &line["data"];
            match (line["kind"].as_str(), data["event"].as_str()) {
                (Some("call"), Some(event)) => {
                    let Some(call) = data["call"].as_u64() else { continue };
                    if event == "request" {
                        requests.insert(call);
                    } else {
                        replies.insert(call, line);
                    }
                }
                (Some("stage"), Some(event)) => {
                    // One run of a stage has these on both lines. The turn is
                    // not one of them: it moves on while the stage runs.
                    let key = [
                        &data["stage"],
                        &data["try"],
                        &line["work"],
                        &line["bundle"],
                        &line["plan"],
                    ]
                    .map(Value::to_string)
                    .join(" ");
                    let runs = open.entry(key).or_default();
                    if event == "input" {
                        runs.push((at, line["ts"].as_u64().unwrap_or(0)));
                    } else if let Some((_, ts)) = runs.pop() {
                        started.insert(at, ts);
                    }
                }
                _ => {}
            }
        }
        Self {
            replies,
            requests,
            unended: open.into_values().flatten().map(|(at, _)| at).collect(),
            started,
            work_width,
        }
    }

    fn event(&self, out: &mut String, at: usize, line: &Value, full: bool, offset: FixedOffset) {
        let data = &line["data"];
        let call = data["call"].as_u64();
        let mut also = None;
        let (what, under) = match line["kind"].as_str().unwrap_or_default() {
            "call" if data["event"] == "request" => {
                let reply = call.and_then(|c| self.replies.get(&c)).map(|r| &r["data"]);
                also = reply;
                (events::call(Some(data), reply), Vec::new())
            }
            // Shown on the line of its request.
            "call" if call.is_some_and(|c| self.requests.contains(&c)) => return,
            "call" => (events::call(None, Some(data)), Vec::new()),
            "stage" => {
                let took = self
                    .started
                    .get(&at)
                    .map(|start| line["ts"].as_u64().unwrap_or(0).saturating_sub(*start));
                (
                    events::stage(data, took, self.unended.contains(&at)),
                    events::answers(data),
                )
            }
            "check" => (events::check(data), Vec::new()),
            "break" => events::broken(data),
            "tool" => (events::tool(data), Vec::new()),
            "turn" => events::turn(data),
            "attempt" => events::attempt(data),
            "lost" => (
                format!("LOST: {} trace lines could not be written", data["count"]),
                Vec::new(),
            ),
            kind => (events::one_line(kind), Vec::new()),
        };

        out.push_str(&self.columns(line, offset));
        out.push_str(&what);
        out.push('\n');
        for text in under {
            out.push_str(UNDER);
            out.push_str(&text);
            out.push('\n');
        }
        if full {
            for data in std::iter::once(data).chain(also) {
                whole::push(out, data, UNDER.len());
            }
        }
    }

    /// Time, role, Work, attempt and turn.
    fn columns(&self, line: &Value, offset: FixedOffset) -> String {
        let time = line["ts"]
            .as_i64()
            .and_then(DateTime::from_timestamp_millis)
            .map_or_else(
                || "??:??:??".to_string(),
                |t| t.with_timezone(&offset).format("%H:%M:%S").to_string(),
            );
        let number = |key: &str, prefix: &str| match line[key].as_u64() {
            Some(n) if n > 0 => format!("{prefix}{n}"),
            _ => "-".to_string(),
        };
        format!(
            "{time}  {role:<11}  {work:<width$}  {attempt:<3} {turn:<4}  ",
            role = line["role"].as_str().unwrap_or("-"),
            work = line["work"].as_str().unwrap_or("-"),
            width = self.work_width,
            attempt = number("attempt", "a"),
            turn = number("iteration", "t"),
        )
    }
}

#[cfg(test)]
mod tests;
