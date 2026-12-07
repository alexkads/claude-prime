//! `prime flow`: what it adds to the requests of the mod and to the answers of the flow program.

#![allow(clippy::unwrap_used, clippy::panic)]

mod common;

use std::fs;
use std::path::{Path, PathBuf};

use common::call;
use serde_json::{Value, json};

const FLOW: &str = "format = 1\nname = \"mine\"\nversion = 1\ndescription = \"d\"\n[states.one]\nentry = true\nkind = \"command\"\nrun = 'sh \"$PRIME_FLOW_DIR/nodes/n.sh\"'\noutputs = { text = \"text\" }\n";

struct Place {
    _folder: tempfile::TempDir,
    data: PathBuf,
    root: PathBuf,
    home: PathBuf,
    project: PathBuf,
}

impl Place {
    fn new() -> Self {
        let folder = tempfile::tempdir().unwrap();
        let base = folder.path().canonicalize().unwrap();
        let place = Self {
            data: base.join("data"),
            root: base.join("mod"),
            home: base.join("home"),
            project: base.join("project"),
            _folder: folder,
        };
        for dir in [&place.data, &place.root, &place.home, &place.project] {
            fs::create_dir_all(dir).unwrap();
        }
        place
    }

    fn ask(&self, request: Value) -> Value {
        call(
            "flow",
            &request,
            &[
                ("PRIME_DATA", &self.data),
                ("PRIME_ROOT", &self.root),
                ("HOME", &self.home),
            ],
        )
    }

    fn unfinished(&self, session: &str) -> Value {
        self.ask(json!({ "op": "unfinished", "session": session }))["run"].clone()
    }

    fn add_run(&self, run: &str, session: &str, status: &str) -> PathBuf {
        let folder = self.data.join("runs").join(run);
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("session"), session).unwrap();
        fs::write(
            folder.join("state.json"),
            json!({ "status": status }).to_string(),
        )
        .unwrap();
        folder
    }
}

fn write_flow(dir: &Path, script: &str) {
    fs::create_dir_all(dir.join("nodes")).unwrap();
    fs::write(dir.join("machine.toml"), FLOW).unwrap();
    fs::write(dir.join("nodes/n.sh"), script).unwrap();
}

#[test]
fn only_the_last_run_of_the_session_and_only_if_it_can_go_on() {
    let p = Place::new();
    assert_eq!(p.unfinished("a"), Value::Null);
    let first = p.add_run("1-1", "a", "paused");
    let second = p.add_run("2-1", "b", "running");
    // Refused: it has no session.
    fs::create_dir_all(p.data.join("runs/3-1/flow")).unwrap();
    assert_eq!(p.unfinished("a"), json!(first));
    assert_eq!(p.unfinished("b"), json!(second));
    p.add_run("4-1", "a", "completed");
    assert_eq!(p.unfinished("a"), Value::Null);
}

#[test]
fn finds_the_flows_of_each_level() {
    let p = Place::new();
    write_flow(&p.project.join(".claude/flows/mine"), "printf '{}'\n");
    let mut user = FLOW.replace("\"mine\"", "\"theirs\"");
    user.push_str("");
    fs::create_dir_all(p.home.join(".claude/flows/theirs/nodes")).unwrap();
    fs::write(p.home.join(".claude/flows/theirs/machine.toml"), user).unwrap();
    fs::create_dir_all(p.root.join("flows")).unwrap();
    let list = p.ask(json!({ "op": "list", "cwd": p.project }));
    let found: Vec<(String, String)> = list["flows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| {
            (
                f["name"].as_str().unwrap().into(),
                f["source"].as_str().unwrap().into(),
            )
        })
        .collect();
    assert!(found.contains(&("mine".into(), "project".into())), "{list}");
    assert!(found.contains(&("theirs".into(), "user".into())), "{list}");
    // Opened in the home folder: its flows are the user's own, not of a project.
    let list = p.ask(json!({ "op": "list", "cwd": p.home }));
    let sources: Vec<&str> = list["flows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["source"].as_str().unwrap())
        .collect();
    assert_eq!(sources, ["user"], "{list}");
}

#[test]
fn a_refusal_shows_the_files_and_a_start_keeps_the_session() {
    let p = Place::new();
    let flow = p.project.join(".claude/flows/mine");
    write_flow(&flow, "printf '{\"text\": \"hi\"}'\n");
    let start = || {
        p.ask(json!({ "op": "start", "text": "mine", "cwd": p.project, "session": "s-1", "language": "en" }))
    };
    let refusal = start()["refusal"].clone();
    assert!(refusal.get("saved").is_none(), "{refusal}");
    assert_eq!(refusal["hidden"], json!([]));
    assert_eq!(
        refusal["files"],
        json!([
            { "name": "machine.toml", "change": "new", "diff": format!("@@ -0,0 +1,{} @@\n{}", FLOW.lines().count(), FLOW.lines().map(|l| format!("+{l}")).collect::<Vec<_>>().join("\n")) },
            { "name": "nodes/n.sh", "change": "new", "diff": "@@ -0,0 +1 @@\n+printf '{\"text\": \"hi\"}'" },
        ])
    );
    assert_eq!(refusal["steps"][0]["command"], true);
    assert!(
        refusal["text"]
            .as_str()
            .unwrap()
            .contains("- one: sh \"$PRIME_FLOW_DIR/nodes/n.sh\"")
    );
    assert_eq!(p.unfinished("s-1"), Value::Null);

    p.ask(json!({ "op": "approve", "name": "mine", "cwd": p.project }));
    fs::write(flow.join("nodes/n.sh"), "printf '{\"text\": \"bye\"}'\n").unwrap();
    let refusal = start()["refusal"].clone();
    assert_eq!(
        refusal["files"][1],
        json!({ "name": "nodes/n.sh", "change": "changed", "diff": "@@ -1 +1 @@\n-printf '{\"text\": \"hi\"}'\n+printf '{\"text\": \"bye\"}'" })
    );
    assert_eq!(refusal["files"][0]["change"], "same");

    p.ask(json!({ "op": "approve", "name": "mine", "cwd": p.project }));
    let started = start();
    let run = PathBuf::from(started["run"].as_str().unwrap());
    assert!(run.starts_with(p.data.join("runs")), "{started}");
    assert_eq!(fs::read_to_string(run.join("session")).unwrap(), "s-1");
    assert_eq!(p.unfinished("s-1"), json!(run));
    let action = &started["actions"][0];
    assert_eq!(action["type"], "command");
    assert_eq!(action["command"], "sh \"$PRIME_FLOW_DIR/nodes/n.sh\"");
    assert_eq!(action["dir"], json!(run.join("flow/mine")));
    assert_eq!(action["cwd"], json!(p.project));
    assert_eq!(action["timeout"], 60.0);

    // The step runs as the mod runs it, and the flow ends with what it printed.
    let mut request = action.clone();
    request["language"] = json!("en");
    let outcome = call("step", &request, &[]);
    assert_eq!(outcome, json!({ "values": { "text": "bye" } }));
    let mut event = json!({ "type": "outcome", "key": action["key"] });
    for (k, v) in outcome.as_object().unwrap() {
        event[k] = v.clone();
    }
    let done = p.ask(json!({ "op": "event", "run": run, "event": event }));
    assert_eq!(done["view"]["status"], "completed", "{done}");
    assert_eq!(p.unfinished("s-1"), Value::Null);
}

#[test]
fn without_its_folders_it_says_so() {
    let r = common::run("flow", &json!({ "op": "list", "cwd": "/" }), &[]);
    let out: Value = serde_json::from_slice(&r.stdout).unwrap();
    assert!(
        out["error"].as_str().unwrap().contains("PRIME_DATA"),
        "{out}"
    );
}
