//! `prime metrics`: keeps the local metrics of the mod and sums them up. Nothing here uses the network.
//!
//! In:  `{op: "record", session, model, event}` | `{op: "report"}` | `{op: "clear"}`
//! Out: `{written}` | `{file, events, groups}` | `{cleared}`
//!
//! Only what is in [`EVENTS`] is written: numbers, yes or no, and words from a closed list. Anything
//! else is refused, so a command, a path or a text of the user has no way in. The same check runs on
//! what is read.

use std::collections::BTreeSet;
use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write as _};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value, json};
use sha2::{Digest as _, Sha256};
use unicode_properties::{GeneralCategory, UnicodeGeneralCategory as _};

const FILE: &str = "metrics.jsonl";
/// The file before this one: past `MAX_BYTES`, the current one takes its place.
const OLD: &str = "metrics.old.jsonl";
const LOCK: &str = "metrics.lock";
const MAX_BYTES: u64 = 5_000_000;
const MAX_NUMBER: u64 = 1_000_000_000_000;

#[derive(Clone, Copy)]
enum Rule {
    Number,
    YesNo,
    OneOf(&'static [&'static str]),
}

use Rule::{Number, OneOf, YesNo};

type Fields = &'static [(&'static str, Rule)];

/// Each kind of event and its fields. The same list is the type `Metric` of the mod.
const EVENTS: &[(&str, Fields)] = &[
    (
        "gate",
        &[
            ("result", OneOf(&["passed", "failed", "skipped", "error"])),
            ("seconds", Number),
            ("attempt", Number),
            ("autonomous", YesNo),
        ],
    ),
    (
        "autonomous",
        &[
            (
                "why",
                OneOf(&[
                    "rounds",
                    "turns",
                    "tokens",
                    "minutes",
                    "gate",
                    "everyGatePassed",
                    "objectiveCompleted",
                    "notAccepted",
                    "asked",
                    "pressedStop",
                    "interrupted",
                    "turnError",
                    "sessionEnded",
                    "sessionTokens",
                    "error",
                ]),
            ),
            ("rounds", Number),
            ("turns", Number),
            ("tokens", Number),
            ("seconds", Number),
            ("gates", Number),
        ],
    ),
    (
        "objective",
        &[
            (
                "result",
                OneOf(&["created", "completed", "refused", "cleared"]),
            ),
            ("tokens", Number),
        ],
    ),
    (
        "flow",
        &[
            (
                "result",
                OneOf(&["completed", "failed", "paused", "stopped"]),
            ),
            ("seconds", Number),
            ("steps", Number),
            ("failed", Number),
        ],
    ),
    (
        "python",
        &[
            ("result", OneOf(&["done", "failed", "error"])),
            ("seconds", Number),
            ("characters", Number),
            ("cut", YesNo),
            ("subagent", YesNo),
        ],
    ),
    (
        "limit",
        &[
            (
                "result",
                OneOf(&["chosen", "unlimited", "reached", "raised", "stopped"]),
            ),
            ("tokens", Number),
        ],
    ),
];

const COMMON: [&str; 3] = ["session", "version", "model"];

pub fn main(request: Value) -> Result<Value, String> {
    let data = crate::data()?;
    match request["op"].as_str() {
        Some("record") => record(&data, &request),
        Some("report") => report(&data),
        Some("clear") => clear(&data),
        _ => Err(format!("unknown op: {}", request["op"])),
    }
}

fn fields(kind: &str) -> Option<Fields> {
    EVENTS.iter().find(|(k, _)| *k == kind).map(|(_, f)| *f)
}

/// A whole number: `3.0` is not one, as in Python.
fn is_number(value: &Value) -> bool {
    value.as_u64().is_some_and(|n| n <= MAX_NUMBER)
}

fn fits(rule: Rule, value: &Value) -> bool {
    match rule {
        Number => is_number(value),
        YesNo => value.is_boolean(),
        OneOf(words) => value.as_str().is_some_and(|v| words.contains(&v)),
    }
}

fn common_fits(key: &str, text: &str) -> bool {
    match key {
        "session" => {
            text.len() == 12 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        }
        "version" => is_version(text),
        _ => is_model(text),
    }
}

/// `\d{1,4}\.\d{1,4}\.\d{1,4}|unknown`, with `\d` as Python reads it: any decimal digit.
fn is_version(text: &str) -> bool {
    let parts: Vec<&str> = text.split('.').collect();
    text == "unknown"
        || (parts.len() == 3
            && parts.iter().all(|p| {
                (1..=4).contains(&p.chars().count())
                    && p.chars()
                        .all(|c| c.general_category() == GeneralCategory::DecimalNumber)
            }))
}

/// `claude-[a-z0-9.-]{1,40}(\[1m\])?|other|unknown`. Other names may have the account of the user, as
/// the ARN of Bedrock has.
fn is_model(text: &str) -> bool {
    if text == "other" || text == "unknown" {
        return true;
    }
    let Some(rest) = text.strip_prefix("claude-") else {
        return false;
    };
    let rest = rest.strip_suffix("[1m]").unwrap_or(rest);
    let name = |t: &str| {
        (1..=40).contains(&t.len())
            && t.bytes()
                .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'.' | b'-'))
    };
    name(rest)
}

/// Whether a line has exactly the fields of its event, and nothing that is not in the closed lists.
fn is_valid(line: &Value) -> bool {
    let (Some(keys), Some(fields)) = (line.as_object(), line["kind"].as_str().and_then(fields))
    else {
        return false;
    };
    let mut expected: BTreeSet<&str> = ["at", "kind"].into_iter().chain(COMMON).collect();
    expected.extend(fields.iter().map(|(name, _)| *name));
    keys.keys().map(String::as_str).collect::<BTreeSet<_>>() == expected
        && is_number(&line["at"])
        && COMMON
            .iter()
            .all(|k| line[*k].as_str().is_some_and(|v| common_fits(k, v)))
        && fields.iter().all(|(name, rule)| fits(*rule, &line[*name]))
}

fn version() -> String {
    let found = crate::root().ok().and_then(|root| {
        let text = fs::read_to_string(root.join(".claude-plugin").join("plugin.json")).ok()?;
        let value: Value = serde_json::from_str(&text).ok()?;
        value["version"].as_str().map(str::to_string)
    });
    found
        .filter(|v| is_version(v))
        .unwrap_or_else(|| "unknown".into())
}

/// Sessions that are open together write to the same file.
fn locked<T>(data: &Path, work: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    let error = |e: std::io::Error| format!("{}: {e}", data.display());
    fs::create_dir_all(data).map_err(error)?;
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(data.join(LOCK))
        .map_err(error)?;
    lock.lock().map_err(error)?;
    let result = work();
    drop(lock);
    result
}

fn record(data: &Path, request: &Value) -> Result<Value, String> {
    let model = match &request["model"] {
        Value::String(m) if !m.is_empty() => m.clone(),
        Value::Null | Value::String(_) | Value::Bool(false) => "unknown".into(),
        _ => "other".into(),
    };
    let session = match &request["session"] {
        Value::String(s) => s.clone(),
        Value::Null => "None".into(),
        Value::Bool(b) => if *b { "True" } else { "False" }.into(),
        other => other.to_string(),
    };
    let Some(event) = request["event"].as_object() else {
        return Ok(json!({ "written": false }));
    };
    let mut line: Map<String, Value> = event.clone();
    let at = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    line.insert("at".into(), json!(at));
    // Groups the events of a session without keeping its id.
    let digest: String = Sha256::digest(session.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    line.insert("session".into(), json!(digest[..12]));
    line.insert("version".into(), json!(version()));
    let model = if is_model(&model) {
        model
    } else {
        "other".into()
    };
    line.insert("model".into(), json!(model));
    let line = Value::Object(line);
    if !is_valid(&line) {
        return Ok(json!({ "written": false }));
    }
    let file = data.join(FILE);
    locked(data, || {
        let error = |e: std::io::Error| format!("{}: {e}", file.display());
        if fs::metadata(&file).is_ok_and(|m| m.len() >= MAX_BYTES) {
            fs::rename(&file, data.join(OLD)).map_err(error)?;
        }
        // Only the user reads it, and a link in its place is not followed.
        let mut out = OpenOptions::new()
            .append(true)
            .create(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&file)
            .map_err(error)?;
        out.write_all(format!("{}\n", python_json(&line)).as_bytes())
            .map_err(error)
    })?;
    Ok(json!({ "written": true }))
}

/// A line as Python's `json.dumps` writes it, as the file always had. Only for the plain values of
/// a valid line.
fn python_json(line: &Value) -> String {
    let Some(line) = line.as_object() else {
        return line.to_string();
    };
    let fields: Vec<String> = line
        .iter()
        .map(|(k, v)| format!("{}: {v}", Value::String(k.clone())))
        .collect();
    format!("{{{}}}", fields.join(", "))
}

fn read(data: &Path) -> Result<Vec<Map<String, Value>>, String> {
    locked(data, || {
        let mut lines = Vec::new();
        for name in [OLD, FILE] {
            let path = data.join(name);
            let bytes = match fs::read(&path) {
                Ok(bytes) => bytes,
                Err(e) if e.kind() == ErrorKind::NotFound => continue,
                Err(e) => return Err(format!("{}: {e}", path.display())),
            };
            for raw in String::from_utf8_lossy(&bytes).lines() {
                if let Ok(line) = serde_json::from_str::<Value>(raw)
                    && is_valid(&line)
                    && let Value::Object(line) = line
                {
                    lines.push(line);
                }
            }
        }
        Ok(lines)
    })
}

fn clear(data: &Path) -> Result<Value, String> {
    locked(data, || {
        for name in [FILE, OLD] {
            let path = data.join(name);
            match fs::remove_file(&path) {
                Err(e) if e.kind() != ErrorKind::NotFound => {
                    return Err(format!("{}: {e}", path.display()));
                }
                _ => {}
            }
        }
        Ok(())
    })?;
    Ok(json!({ "cleared": true }))
}

/// Python's `round(statistics.median(numbers))`: a half goes to the even number.
fn median(mut numbers: Vec<i64>) -> Option<i64> {
    if numbers.is_empty() {
        return None;
    }
    numbers.sort_unstable();
    let middle = numbers.len() / 2;
    if numbers.len() % 2 == 1 {
        return Some(numbers[middle]);
    }
    let sum = i128::from(numbers[middle - 1]) + i128::from(numbers[middle]);
    let low = sum.div_euclid(2);
    let rounded = if sum.rem_euclid(2) == 0 || low % 2 == 0 {
        low
    } else {
        low + 1
    };
    i64::try_from(rounded).ok()
}

type Line = Map<String, Value>;
type Group = (String, String);

fn text<'a>(line: &'a Line, key: &str) -> &'a str {
    line.get(key).and_then(Value::as_str).unwrap_or_default()
}

fn number(line: &Line, key: &str) -> i64 {
    line.get(key).and_then(Value::as_i64).unwrap_or_default()
}

fn group_of(line: &Line) -> Group {
    (text(line, "version").into(), text(line, "model").into())
}

/// Each objective created, as (group, completed, tokens or None). It belongs to where it ended, or
/// got to.
fn objectives(lines: &[Line]) -> Vec<(Group, bool, Option<i64>)> {
    let mut sessions: Vec<(&str, Vec<&Line>)> = Vec::new();
    for line in lines {
        let session = text(line, "session");
        match sessions.iter_mut().find(|(s, _)| *s == session) {
            Some((_, events)) => events.push(line),
            None => sessions.push((session, vec![line])),
        }
    }
    let mut found = Vec::new();
    for (_, events) in sessions {
        let mut opened: Option<&Line> = None;
        for line in &events {
            if text(line, "kind") != "objective" || text(line, "result") == "refused" {
                continue;
            }
            if let Some(start) = opened {
                let completed = text(line, "result") == "completed";
                // A session that opens again may have lost the count.
                let spent = number(line, "tokens") - number(start, "tokens");
                found.push((
                    group_of(line),
                    completed,
                    (completed && spent > 0).then_some(spent),
                ));
            }
            opened = (text(line, "result") == "created").then_some(*line);
        }
        if opened.is_some()
            && let Some(last) = events.last()
        {
            found.push((group_of(last), false, None));
        }
    }
    found
}

fn report(data: &Path) -> Result<Value, String> {
    let lines = read(data)?;
    let mut groups: Vec<(Group, Vec<&Line>)> = Vec::new();
    for line in &lines {
        let group = group_of(line);
        match groups.iter_mut().find(|(g, _)| *g == group) {
            Some((_, events)) => events.push(line),
            None => groups.push((group, vec![line])),
        }
    }
    let ended = objectives(&lines);
    let mut result: Vec<Value> = Vec::new();
    for (group, events) in &groups {
        let of = |kind: &str| -> Vec<&Line> {
            events
                .iter()
                .copied()
                .filter(|e| text(e, "kind") == kind)
                .collect()
        };
        let count = |kind: &str, results: &[&str]| {
            of(kind)
                .iter()
                .filter(|e| results.contains(&text(e, "result")))
                .count()
        };
        let mine: Vec<&(Group, bool, Option<i64>)> =
            ended.iter().filter(|o| o.0 == *group).collect();
        let gates = of("gate");
        let ran: Vec<&Line> = gates
            .iter()
            .copied()
            .filter(|g| matches!(text(g, "result"), "passed" | "failed"))
            .collect();
        // The gates of autonomous mode are the ones that check finished work, and the only ones
        // that count attempts.
        let first: Vec<&Line> = ran
            .iter()
            .copied()
            .filter(|g| g.get("autonomous") == Some(&json!(true)) && number(g, "attempt") == 1)
            .collect();
        let autonomous = of("autonomous");
        let mut why = Map::new();
        for e in &autonomous {
            let n = why.get(text(e, "why")).and_then(Value::as_u64).unwrap_or(0);
            why.insert(text(e, "why").to_string(), json!(n + 1));
        }
        let numbers = |list: &[&Line], key: &str| list.iter().map(|e| number(e, key)).collect();
        let sessions: BTreeSet<&str> = events.iter().map(|e| text(e, "session")).collect();
        result.push(json!({
            "version": group.0,
            "model": group.1,
            "last": events.iter().map(|e| number(e, "at")).max(),
            "sessions": sessions.len(),
            "objectives": {
                "total": mine.len(),
                "completed": mine.iter().filter(|o| o.1).count(),
                "refused": count("objective", &["refused"]),
                "tokens": median(mine.iter().filter_map(|o| o.2).collect()),
            },
            "autonomous": {
                "total": autonomous.len(),
                "why": why,
                "tokens": median(numbers(&autonomous, "tokens")),
                "rounds": median(numbers(&autonomous, "rounds")),
            },
            "gates": {
                "total": ran.len(),
                "first": first.len(),
                "firstPassed": first.iter().filter(|g| text(g, "result") == "passed").count(),
                "skipped": count("gate", &["skipped"]),
                "errors": count("gate", &["error"]),
                "seconds": median(numbers(&ran, "seconds")),
            },
            "flows": {
                "total": count("flow", &["completed", "failed", "stopped"]),
                "completed": count("flow", &["completed"]),
                "failed": count("flow", &["failed"]),
                "paused": count("flow", &["paused"]),
            },
            "python": {
                "total": of("python").len(),
                "failed": count("python", &["failed", "error"]),
                "cut": of("python").iter().filter(|e| e.get("cut") == Some(&json!(true))).count(),
            },
            "limit": {
                "reached": count("limit", &["reached"]),
                "raised": count("limit", &["raised"]),
            },
        }));
    }
    result.sort_by_key(|g| std::cmp::Reverse(g["last"].as_i64()));
    let file: PathBuf = data.join(FILE);
    Ok(json!({ "file": file, "events": lines.len(), "groups": result }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_median_rounds_as_python_does() {
        assert_eq!(median(vec![]), None);
        assert_eq!(median(vec![3, 1, 2]), Some(2));
        assert_eq!(median(vec![1, 2]), Some(2));
        assert_eq!(median(vec![2, 3]), Some(2));
        assert_eq!(median(vec![1, 4]), Some(2));
        assert_eq!(median(vec![1000, 9000]), Some(5000));
    }

    #[test]
    fn the_names_are_checked() {
        assert!(is_model("claude-opus-5-5") && is_model("claude-opus-4-6[1m]"));
        assert!(!is_model("claude-opus-5-5\nsecret") && !is_model("claude-") && !is_model("x"));
        assert!(
            is_version("0.13.1")
                && is_version("unknown")
                && !is_version("1.2")
                && !is_version("12345.1.1")
        );
    }

    /// The list of events here and the type `Metric` of the mod are the same.
    #[test]
    fn the_closed_lists_are_the_same_in_the_mod() {
        let types =
            std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/types/index.d.ts"))
                .unwrap();
        let block = |name: &str| {
            let start = types.find(name).unwrap() + name.len();
            let rest = &types[start..];
            rest[..rest.find("\n\n").unwrap_or(rest.len())].to_string()
        };
        let quoted = |text: &str| -> Vec<String> {
            text.split('\'')
                .skip(1)
                .step_by(2)
                .map(str::to_string)
                .collect()
        };
        let why = quoted(&block("export type StopWhy ="));
        let mut kinds = Vec::new();
        for line in block("export type Metric =").lines() {
            let Some(body) = line.trim().strip_prefix("| { kind: '") else {
                continue;
            };
            let (kind, fields) = body.split_once("'; ").unwrap();
            let fields = fields.trim_end_matches(" }");
            let mut found = Vec::new();
            for field in fields.split("; ") {
                let (name, of) = field.split_once(": ").unwrap();
                let rule = match of {
                    "number" => "number".to_string(),
                    "boolean" => "yes or no".to_string(),
                    "StopWhy" => why.join(","),
                    _ => quoted(of).join(","),
                };
                found.push(format!("{name}={rule}"));
            }
            kinds.push(format!("{kind}: {}", found.join(" ")));
        }
        let ours: Vec<String> = EVENTS
            .iter()
            .map(|(kind, fields)| {
                let fields: Vec<String> = fields
                    .iter()
                    .map(|(name, rule)| match rule {
                        Number => format!("{name}=number"),
                        YesNo => format!("{name}=yes or no"),
                        OneOf(words) => format!("{name}={}", words.join(",")),
                    })
                    .collect();
                format!("{kind}: {}", fields.join(" "))
            })
            .collect();
        assert_eq!(kinds, ours, "types/index.d.ts and src/metrics.rs differ");
    }
}
