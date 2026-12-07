//! `prime gate` with real processes.

#![allow(clippy::unwrap_used, clippy::panic)]

mod common;

use std::path::Path;
use std::process::{Command, Stdio};

use common::{alive, call, repository, wait_for};
use serde_json::{Value, json};

fn gate(dir: &Path, command: &str, previous: &Value, timeout: f64) -> Value {
    call(
        "gate",
        &json!({ "command": command, "cwd": dir, "timeout": timeout, "previous": previous }),
        &[],
    )
}

fn write(dir: &Path, name: &str, text: &str) {
    let path = dir.join(name);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

#[test]
fn passed_and_failed() {
    let dir = tempfile::tempdir().unwrap();
    repository(dir.path());
    assert_eq!(gate(dir.path(), "true", &Value::Null, 20.0)["passed"], true);
    let r = gate(dir.path(), "echo reason >&2; exit 2", &Value::Null, 20.0);
    assert_eq!(
        (&r["passed"], &r["code"], &r["output"], &r["skipped"]),
        (&json!(false), &json!(2), &json!("reason"), &json!(false))
    );
}

#[test]
fn runs_again_only_when_the_work_changes() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    repository(dir);
    let fingerprint = gate(dir, "false", &Value::Null, 20.0)["fingerprint"].clone();
    assert_eq!(fingerprint.as_str().unwrap().len(), 64);
    assert_eq!(gate(dir, "true", &fingerprint, 20.0)["skipped"], true);
    write(dir, "target/output", "generated");
    assert_eq!(gate(dir, "true", &fingerprint, 20.0)["skipped"], true);
    write(dir, "new.txt", "a");
    let after = gate(dir, "true", &fingerprint, 20.0);
    assert_eq!(after["skipped"], false);
    write(dir, "new.txt", "b");
    assert_eq!(
        gate(dir, "true", &after["fingerprint"], 20.0)["skipped"],
        false
    );
    std::os::unix::fs::symlink("new.txt", dir.join("link")).unwrap();
    let linked = gate(dir, "true", &Value::Null, 20.0)["fingerprint"].clone();
    assert_ne!(linked, after["fingerprint"]);
    assert_eq!(gate(dir, "true", &linked, 20.0)["skipped"], true);
}

#[test]
fn outside_git_it_always_runs() {
    let outside = tempfile::tempdir().unwrap();
    let r = gate(outside.path(), "true", &Value::Null, 20.0);
    assert_eq!(r["fingerprint"], Value::Null);
    assert_eq!(
        gate(outside.path(), "true", &r["fingerprint"], 20.0)["skipped"],
        false
    );
}

#[test]
fn the_timeout_kills_the_group() {
    let dir = tempfile::tempdir().unwrap();
    let r = gate(dir.path(), "sleep 60 & echo $!; wait", &Value::Null, 1.0);
    assert_eq!((&r["passed"], &r["code"]), (&json!(false), &Value::Null));
    let output = r["output"].as_str().unwrap();
    assert!(output.ends_with("\n[stopped: ran past 1 s]"), "{output}");
    let child: u32 = output.split_whitespace().next().unwrap().parse().unwrap();
    wait_for(|| !alive(child));
}

#[test]
fn a_long_output_keeps_its_end() {
    let dir = tempfile::tempdir().unwrap();
    let r = gate(dir.path(), "seq 1 5000; echo é", &Value::Null, 20.0);
    let output = r["output"].as_str().unwrap();
    assert!(output.starts_with("[start cut]\n"), "{output}");
    assert!(output.ends_with("5000\né"));
    assert_eq!(output.chars().count(), "[start cut]\n".len() + 6000);
}

#[test]
fn speaks_the_language_of_the_request() {
    let dir = tempfile::tempdir().unwrap();
    for (language, said) in [
        ("pt-BR", "parado: passou de 0.5 s"),
        ("es", "detenido: pasó de 0.5 s"),
        ("xx", "stopped: ran past 0.5 s"),
    ] {
        let r = call(
            "gate",
            &json!({ "command": "sleep 9", "cwd": dir.path(), "timeout": 0.5, "previous": null, "language": language }),
            &[],
        );
        assert!(r["output"].as_str().unwrap().contains(said), "{r}");
    }
}

/// Stopping the gate stops its command, and everything the command started.
#[test]
fn sigterm_kills_the_group() {
    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("child");
    let request = json!({
        "command": format!("sleep 60 & echo $! > {}; wait", marker.display()),
        "cwd": dir.path(), "timeout": 60, "previous": null,
    });
    let mut gate = Command::new(common::PRIME)
        .arg("gate")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    use std::io::Write as _;
    gate.stdin
        .take()
        .unwrap()
        .write_all(request.to_string().as_bytes())
        .unwrap();
    wait_for(|| std::fs::read_to_string(&marker).is_ok_and(|t| t.ends_with('\n')));
    let child: u32 = std::fs::read_to_string(&marker)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    Command::new("/bin/kill")
        .args(["-TERM", &gate.id().to_string()])
        .status()
        .unwrap();
    assert_eq!(gate.wait().unwrap().code(), Some(143));
    wait_for(|| !alive(child));
}
