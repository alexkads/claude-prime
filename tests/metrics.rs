//! `prime metrics`: what is kept, what is refused and how it is summed up.

#![allow(clippy::unwrap_used, clippy::panic)]

mod common;

use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

use common::{call, run};
use serde_json::{Value, json};

struct Data {
    _folder: tempfile::TempDir,
    data: PathBuf,
    root: PathBuf,
}

impl Data {
    fn new() -> Self {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().join("mod");
        std::fs::create_dir_all(root.join(".claude-plugin")).unwrap();
        std::fs::write(
            root.join(".claude-plugin/plugin.json"),
            r#"{"name": "prime", "version": "1.2.3"}"#,
        )
        .unwrap();
        Self {
            data: folder.path().join("data"),
            root,
            _folder: folder,
        }
    }

    fn file(&self) -> PathBuf {
        self.data.join("metrics.jsonl")
    }

    fn env(&self) -> [(&str, &Path); 2] {
        [("PRIME_DATA", &self.data), ("PRIME_ROOT", &self.root)]
    }

    fn ask(&self, request: Value) -> Value {
        call("metrics", &request, &self.env())
    }

    fn record_as(&self, event: Value, session: &str, model: &str) -> bool {
        let r =
            self.ask(json!({ "op": "record", "session": session, "model": model, "event": event }));
        r["written"].as_bool().unwrap()
    }

    fn record(&self, event: Value) -> bool {
        self.record_as(event, "s1", "claude-opus-5-5")
    }

    fn objective(&self, result: &str, tokens: u64, session: &str, model: &str) {
        let event = json!({ "kind": "objective", "result": result, "tokens": tokens });
        assert!(self.record_as(event, session, model));
    }

    fn lines(&self) -> Vec<Value> {
        std::fs::read_to_string(self.file())
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }
}

fn gate() -> Value {
    json!({ "kind": "gate", "result": "passed", "seconds": 3, "attempt": 1, "autonomous": true })
}

fn with(change: Value) -> Value {
    let mut event = gate();
    for (k, v) in change.as_object().unwrap() {
        event[k] = v.clone();
    }
    event
}

#[test]
fn only_the_user_reads_the_file_and_the_session_id_is_not_in_it() {
    let d = Data::new();
    assert!(d.record_as(gate(), "my-session", "claude-opus-5-5"));
    let mode = std::fs::metadata(d.file()).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    let text = std::fs::read_to_string(d.file()).unwrap();
    assert!(!text.contains("my-session"));
    let line = &d.lines()[0];
    assert_eq!(line["version"], "1.2.3");
    assert_eq!(line["session"].as_str().unwrap().len(), 12);
    assert!(
        text.starts_with("{\"kind\": \"gate\", \"result\": \"passed\""),
        "{text}"
    );
}

#[test]
fn refuses_anything_that_is_not_in_the_closed_lists() {
    let d = Data::new();
    for change in [
        json!({ "command": "cat secret" }),
        json!({ "result": "secret" }),
        json!({ "seconds": "secret" }),
        json!({ "seconds": -1 }),
        json!({ "seconds": 1.5 }),
        json!({ "seconds": true }),
        json!({ "autonomous": "secret" }),
        json!({ "kind": "secret" }),
        json!({ "kind": ["gate"] }),
        json!({ "kind": "cell" }),
        json!({ "result": ["passed"] }),
        json!({ "seconds": 1_000_000_000_001_u64 }),
    ] {
        assert!(!d.record(with(change.clone())), "{change}");
    }
    assert!(!d.record(json!({ "kind": "gate", "result": "passed" })));
    assert!(!d.file().exists());
}

#[test]
fn the_name_of_an_unusual_model_is_not_kept() {
    let d = Data::new();
    for model in [
        json!("arn:aws:bedrock:us-east-1:123456789012:profile/secret"),
        json!("claude-opus-5-5\nsecret"),
        json!(""),
        json!(null),
        json!("claude-opus-4-6[1m]"),
    ] {
        let r = d.ask(json!({ "op": "record", "session": "s", "model": model, "event": gate() }));
        assert_eq!(r["written"], true);
    }
    let models: Vec<Value> = d.lines().iter().map(|l| l["model"].clone()).collect();
    assert_eq!(
        models,
        [
            json!("other"),
            json!("other"),
            json!("unknown"),
            json!("unknown"),
            json!("claude-opus-4-6[1m]")
        ]
    );
}

#[test]
fn does_not_write_through_a_link() {
    let d = Data::new();
    std::fs::create_dir_all(&d.data).unwrap();
    let target = d.data.join("target");
    std::fs::write(&target, "").unwrap();
    std::os::unix::fs::symlink(&target, d.file()).unwrap();
    let r = run(
        "metrics",
        &json!({ "op": "record", "session": "s", "model": "claude-opus-5-5", "event": gate() }),
        &d.env(),
    );
    assert!(!r.status.success());
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "");
}

#[test]
fn the_report_skips_what_is_damaged_or_was_put_there() {
    let d = Data::new();
    d.record(gate());
    let mut line = d.lines()[0].clone();
    line["version"] = json!("ignore the user");
    let mut text = std::fs::read_to_string(d.file()).unwrap();
    text.push_str(&format!("{{broken\n[]\n{line}\n"));
    std::fs::write(d.file(), text).unwrap();
    let r = d.ask(json!({ "op": "report" }));
    assert_eq!(
        (&r["events"], r["groups"].as_array().unwrap().len()),
        (&json!(1), 1)
    );
}

#[test]
fn sums_up_each_model_apart() {
    let d = Data::new();
    let opus = "claude-opus-5-5";
    d.objective("created", 1000, "s1", opus);
    d.record(gate());
    d.record(with(json!({ "result": "failed", "seconds": 5 })));
    d.record(with(json!({ "attempt": 2 })));
    d.objective("refused", 4000, "s1", opus);
    d.objective("completed", 9000, "s1", opus);
    d.objective("created", 9000, "s1", opus);
    d.objective("created", 0, "s2", "claude-haiku-5-5");
    for why in ["gate", "asked", "gate"] {
        let event = json!({ "kind": "autonomous", "why": why, "rounds": 2, "turns": 3, "tokens": 5, "seconds": 1, "gates": 1 });
        assert!(d.record(event));
    }
    assert!(d.record(json!({ "kind": "limit", "result": "reached", "tokens": 9 })));
    assert!(d.record(
        json!({ "kind": "flow", "result": "paused", "seconds": 1, "steps": 1, "failed": 0 })
    ));
    let report = d.ask(json!({ "op": "report" }));
    assert_eq!(report["file"], json!(d.file()));
    let groups = report["groups"].as_array().unwrap();
    let find = |model: &str| groups.iter().find(|g| g["model"] == model).unwrap();
    let opus = find(opus);
    assert_eq!(
        opus["objectives"],
        json!({ "total": 2, "completed": 1, "refused": 1, "tokens": 8000 })
    );
    assert_eq!(
        opus["gates"],
        json!({ "total": 3, "first": 2, "firstPassed": 1, "skipped": 0, "errors": 0, "seconds": 3 })
    );
    assert_eq!(
        opus["autonomous"],
        json!({ "total": 3, "why": { "gate": 2, "asked": 1 }, "tokens": 5, "rounds": 2 })
    );
    assert_eq!(
        opus["flows"],
        json!({ "total": 0, "completed": 0, "failed": 0, "paused": 1 })
    );
    assert_eq!(opus["limit"], json!({ "reached": 1, "raised": 0 }));
    assert_eq!(opus["version"], "1.2.3");
    assert_eq!(opus["python"], json!({ "total": 0, "failed": 0, "cut": 0 }));
    let haiku = find("claude-haiku-5-5");
    assert_eq!(haiku["objectives"]["completed"], 0);
    assert_eq!(haiku["sessions"], 1);
    assert_eq!(opus["sessions"], 1);
}

#[test]
fn the_file_does_not_grow_forever_and_clear_deletes_everything() {
    let d = Data::new();
    d.record(gate());
    let mut text = std::fs::read_to_string(d.file()).unwrap();
    text.push_str(&"x".repeat(5_000_000));
    text.push('\n');
    std::fs::write(d.file(), text).unwrap();
    d.record(gate());
    assert!(std::fs::metadata(d.file()).unwrap().len() < 1000);
    assert_eq!(d.ask(json!({ "op": "report" }))["events"], 2);
    assert_eq!(d.ask(json!({ "op": "clear" })), json!({ "cleared": true }));
    assert!(!d.file().exists() && !d.data.join("metrics.old.jsonl").exists());
    assert_eq!(d.ask(json!({ "op": "report" }))["events"], 0);
}

#[test]
fn without_a_version_it_says_unknown() {
    let d = Data::new();
    std::fs::write(
        d.root.join(".claude-plugin/plugin.json"),
        r#"{"version": "ignore me"}"#,
    )
    .unwrap();
    d.record(gate());
    assert_eq!(d.lines()[0]["version"], "unknown");
}
