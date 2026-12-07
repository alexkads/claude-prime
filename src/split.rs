//! `prime split-changes`: the first step of the flow `review-changes`.
//!
//! In:  the inputs of the step, `{base}`
//! Out: `{parts}`: the changed files in up to six parts, keeping neighbours together

use std::collections::BTreeSet;
use std::process::Command;

use serde_json::{Value, json};

const PARTS: usize = 6;

pub fn main(inputs: Value) -> Result<Value, String> {
    let base = inputs["base"].as_str().ok_or("the input base is missing")?;
    if base.starts_with('-') {
        return Err(format!("invalid base: {base}"));
    }
    let mut files = BTreeSet::new();
    files.extend(git(&[
        "diff",
        "--name-only",
        "--relative",
        "-z",
        base,
        "--",
    ])?);
    files.extend(git(&["ls-files", "--others", "--exclude-standard", "-z"])?);
    let files: Vec<String> = files.into_iter().collect();
    if files.is_empty() {
        return Err(format!("no changes compared with {base}"));
    }
    let size = files.len().div_ceil(PARTS);
    let parts: Vec<String> = files.chunks(size).map(|part| part.join("\n")).collect();
    Ok(json!({ "parts": parts }))
}

fn git(args: &[&str]) -> Result<Vec<String>, String> {
    let r = Command::new("git")
        .args(args)
        .output()
        .map_err(|e| format!("git: {e}"))?;
    if !r.status.success() {
        return Err(String::from_utf8_lossy(&r.stderr).trim().to_string());
    }
    Ok(String::from_utf8_lossy(&r.stdout)
        .split('\0')
        .filter(|name| !name.is_empty())
        .map(str::to_string)
        .collect())
}
