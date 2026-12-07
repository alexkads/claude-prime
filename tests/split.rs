//! `prime split-changes`, the first step of the flow `review-changes`.

#![allow(clippy::unwrap_used, clippy::panic)]

mod common;

use std::process::{Command, Stdio};

use common::repository;
use serde_json::{Value, json};

fn split(dir: &std::path::Path, base: &str) -> (bool, Value, String) {
    let mut child = Command::new(common::PRIME)
        .arg("split-changes")
        .current_dir(dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    use std::io::Write as _;
    child
        .stdin
        .take()
        .unwrap()
        .write_all(json!({ "base": base }).to_string().as_bytes())
        .unwrap();
    let r = child.wait_with_output().unwrap();
    let out = serde_json::from_slice(&r.stdout).unwrap_or(Value::Null);
    (
        r.status.success(),
        out,
        String::from_utf8_lossy(&r.stderr).into_owned(),
    )
}

#[test]
fn splits_the_changed_files_into_six_parts_at_most() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    repository(dir);
    let (ok, _, error) = split(dir, "HEAD");
    assert!(
        !ok && error.contains("no changes compared with HEAD"),
        "{error}"
    );
    let (ok, _, error) = split(dir, "--output=x");
    assert!(!ok && error.contains("invalid base: --output=x"), "{error}");
    let (ok, _, error) = split(dir, "nothing-here");
    assert!(!ok && !error.trim().is_empty());

    std::fs::write(dir.join("tracked.txt"), "a").unwrap();
    common::git(dir, &["add", "tracked.txt"]);
    common::git(
        dir,
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-q",
            "-m",
            "t",
        ],
    );
    std::fs::write(dir.join("tracked.txt"), "b").unwrap();
    for name in ["b", "c", "d", "e", "f", "g", "h"] {
        std::fs::write(dir.join(name), "new").unwrap();
    }
    let (ok, out, error) = split(dir, "HEAD");
    assert!(ok, "{error}");
    assert_eq!(
        out,
        json!({ "parts": ["b\nc", "d\ne", "f\ng", "h\ntracked.txt"] })
    );
}
