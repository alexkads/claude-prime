//! `prime step` with real processes.

#![allow(clippy::unwrap_used, clippy::panic)]

mod common;

use std::path::Path;

use common::{alive, call, wait_for};
use serde_json::{Value, json};

/// Runs `command` as the flow program asks, and checks the pid file is gone at the end.
fn step(dir: &Path, command: &str, inputs: Value, timeout: f64, language: &str) -> Value {
    let pid = dir.join("0.0.1.pid");
    let r = call(
        "step",
        &json!({
            "type": "command", "key": "0.0.1", "command": command, "dir": dir.join("flow"),
            "inputs": inputs, "cwd": dir, "pid": pid, "timeout": timeout, "language": language,
        }),
        &[],
    );
    assert!(!pid.exists());
    r
}

#[test]
fn gives_the_json_object_it_prints() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("flow")).unwrap();
    std::fs::write(
        dir.path().join("flow/n.sh"),
        "read -r inputs\necho noise >&2\nprintf '{\"got\": %s, \"dir\": \"%s\", \"here\": \"%s\"}' \"$inputs\" \"$(basename \"$PRIME_FLOW_DIR\")\" \"$(cat here.txt)\"\n",
    )
    .unwrap();
    std::fs::write(dir.path().join("here.txt"), "project").unwrap();
    let r = step(
        dir.path(),
        "bash \"$PRIME_FLOW_DIR/n.sh\"",
        json!({ "a": 1 }),
        20.0,
        "",
    );
    assert_eq!(
        r,
        json!({ "values": { "got": { "a": 1 }, "dir": "flow", "here": "project" } })
    );
    // The bootstrap's own variable reaches the command.
    let r = step(
        dir.path(),
        "test -x \"$PRIME\" && printf '{}'",
        json!({}),
        20.0,
        "",
    );
    assert_eq!(r, json!({ "values": {} }));
}

#[test]
fn errors_arrive_as_text() {
    let dir = tempfile::tempdir().unwrap();
    let r = step(dir.path(), "echo no base >&2; exit 3", json!({}), 20.0, "");
    assert_eq!(r, json!({ "error": "exited with 3: no base" }));
    let r = step(dir.path(), "echo '[1]'", json!({}), 20.0, "");
    assert!(
        r["error"]
            .as_str()
            .unwrap()
            .contains("did not print a JSON object"),
        "{r}"
    );
    let r = step(dir.path(), "echo sem objeto >&2", json!({}), 20.0, "pt-BR");
    assert_eq!(
        r,
        json!({ "error": "terminou com 0 mas não imprimiu um objeto JSON no stdout: sem objeto" })
    );
    let r = step(dir.path(), "kill -9 $$", json!({}), 20.0, "");
    assert!(
        r["error"].as_str().unwrap().starts_with("exited with -9"),
        "{r}"
    );
}

#[test]
fn a_command_that_does_not_read_its_inputs_still_ends() {
    let dir = tempfile::tempdir().unwrap();
    let big = "x".repeat(1 << 20);
    let r = step(
        dir.path(),
        "printf '{\"n\": 1}'",
        json!({ "big": big }),
        20.0,
        "",
    );
    assert_eq!(r, json!({ "values": { "n": 1 } }));
}

#[test]
fn the_timeout_kills_everything() {
    let dir = tempfile::tempdir().unwrap();
    let seen = dir.path().join("child");
    let command = format!("sleep 60 & echo $! > {}; sleep 60", seen.display());
    let r = step(dir.path(), &command, json!({}), 1.0, "es");
    assert_eq!(r, json!({ "error": "pasó de 1 s", "timed_out": true }));
    let child: u32 = std::fs::read_to_string(&seen)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    wait_for(|| !alive(child));
}

#[test]
fn what_the_command_leaves_behind_ends_with_it() {
    let dir = tempfile::tempdir().unwrap();
    let seen = dir.path().join("child");
    let command = format!("sleep 60 & echo $! > {}; printf '{{}}'", seen.display());
    assert_eq!(
        step(dir.path(), &command, json!({}), 20.0, ""),
        json!({ "values": {} })
    );
    let child: u32 = std::fs::read_to_string(&seen)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    wait_for(|| !alive(child));
}
