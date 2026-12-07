//! `prime gate`: runs the command that says whether the work is done.
//!
//! In:  `{command, cwd, timeout, previous, language}` (previous: the fingerprint of the last run, or null)
//! Out: `{skipped, passed, code, output, fingerprint}`
//!
//! If the workspace has not changed since the previous run, the command does not run again
//! (`skipped: true`). The mod only sends `previous` for a gate that passed. Outside a Git repository,
//! it always runs.

use std::fs;
use std::io::Read as _;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use prime_format::say;
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};

use crate::process::{self, POLL};

const MAX_OUTPUT: usize = 6000;
const GIT_SECONDS: u64 = 60;
const GIT: [&str; 5] = [
    "--no-optional-locks",
    "-c",
    "core.fsmonitor=false",
    "-c",
    "diff.autoRefreshIndex=false",
];
/// Generated folders: the gate itself writes to them, and that is not a change in the work.
const GENERATED: [&str; 6] = [
    "target",
    "node_modules",
    ".next",
    "dist",
    "__pycache__",
    ".pytest_cache",
];
/// After a kill, how long the output may take to close.
const DRAIN: Duration = Duration::from_secs(5);

pub fn main(request: Value) -> Result<Value, String> {
    let command = request["command"]
        .as_str()
        .ok_or("the request has no command")?;
    let cwd = PathBuf::from(request["cwd"].as_str().ok_or("the request has no cwd")?);
    let timeout = request["timeout"]
        .as_f64()
        .ok_or("the request has no timeout")?;
    let before = fingerprint(&cwd);
    if before.is_some() && before.as_deref() == request["previous"].as_str() {
        return Ok(json!({ "skipped": true, "fingerprint": before }));
    }
    let stopped = say!("[stopped: ran past {} s]", "[parado: passou de {} s]", "[detenido: pasó de {} s]"; process::seconds(timeout));
    let (code, output) = run(command, &cwd, timeout, &stopped)?;
    let text = String::from_utf8_lossy(&output);
    let mut text = text
        .trim_matches(|c: char| c.is_whitespace() || ('\x1c'..='\x1f').contains(&c))
        .to_string();
    if text.chars().count() > MAX_OUTPUT {
        let cut = say!("[start cut]", "[início cortado]", "[inicio cortado]");
        text = format!("{cut}\n{}", process::last_chars(&text, MAX_OUTPUT));
    }
    Ok(json!({
        "skipped": false,
        "passed": code == Some(0),
        "code": code,
        "output": text,
        "fingerprint": fingerprint(&cwd),
    }))
}

fn git(cwd: &Path, args: &[&str]) -> Option<Vec<u8>> {
    let mut command = Command::new("git");
    command.args(GIT).args(args).current_dir(cwd);
    process::output(&mut command, Duration::from_secs(GIT_SECONDS))
}

/// Digest of the workspace content, or None when it cannot be known.
fn fingerprint(cwd: &Path) -> Option<String> {
    let root = git(cwd, &["rev-parse", "--show-toplevel"])?;
    let root = PathBuf::from(std::ffi::OsStr::from_bytes(
        root.strip_suffix(b"\n").unwrap_or(&root),
    ));
    let excluded: Vec<String> = GENERATED
        .iter()
        .map(|p| format!(":(exclude,glob)**/{p}/**"))
        .collect();
    let mut filter = vec!["--", "."];
    filter.extend(excluded.iter().map(String::as_str));
    let mut digest = Sha256::new();
    digest.update(git(&root, &["rev-parse", "HEAD"])?);
    let mut diff = vec![
        "diff",
        "--no-ext-diff",
        "--no-textconv",
        "--binary",
        "--submodule=short",
        "--ignore-submodules=none",
        "HEAD",
    ];
    diff.extend(&filter);
    digest.update(git(&root, &diff)?);
    let mut others = vec!["ls-files", "--others", "--exclude-standard", "-z"];
    others.extend(&filter);
    let untracked = git(&root, &others)?;
    let mut names: Vec<&[u8]> = untracked
        .split(|b| *b == 0)
        .filter(|n| !n.is_empty())
        .collect();
    names.sort_unstable();
    for name in names {
        let path = root.join(std::ffi::OsStr::from_bytes(name));
        digest.update(b"\0");
        digest.update(name);
        digest.update(b"\0");
        let meta = fs::symlink_metadata(&path);
        if meta.as_ref().is_ok_and(|m| m.file_type().is_symlink()) {
            digest.update(fs::read_link(&path).ok()?.as_os_str().as_bytes());
        } else if path.is_file() {
            let mut file = fs::File::open(&path).ok()?;
            let mut chunk = vec![0; 1 << 20];
            loop {
                let read = file.read(&mut chunk).ok()?;
                if read == 0 {
                    break;
                }
                digest.update(&chunk[..read]);
            }
        }
    }
    Some(
        digest
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect(),
    )
}

/// The exit code (None when it ran out of time) and stdout and stderr together.
fn run(
    command: &str,
    cwd: &Path,
    timeout: f64,
    stopped: &str,
) -> Result<(Option<i32>, Vec<u8>), String> {
    let terminated = Arc::new(AtomicBool::new(false));
    signal_hook::flag::register(signal_hook::consts::SIGTERM, Arc::clone(&terminated))
        .map_err(|e| format!("could not watch SIGTERM: {e}"))?;
    let (mut reader, writer) = std::io::pipe().map_err(|e| e.to_string())?;
    let mut child = {
        let mut bash = Command::new("/bin/bash");
        bash.args(["-c", command])
            .current_dir(cwd)
            .process_group(0)
            .stdin(Stdio::null())
            .stdout(writer.try_clone().map_err(|e| e.to_string())?)
            .stderr(writer);
        // The command is dropped here, and with it this program's end of the pipe.
        bash.spawn()
            .map_err(|e| format!("{}: {e}", cwd.display()))?
    };
    let pgid = child.id();
    let output = Arc::new(Mutex::new(Vec::new()));
    let closed = Arc::new(AtomicBool::new(false));
    {
        let (output, closed) = (Arc::clone(&output), Arc::clone(&closed));
        thread::spawn(move || {
            let mut chunk = [0; 8192];
            while let Ok(read @ 1..) = reader.read(&mut chunk) {
                if let Ok(mut all) = output.lock() {
                    all.extend_from_slice(&chunk[..read]);
                }
            }
            closed.store(true, Ordering::SeqCst);
        });
    }
    let end = Instant::now() + Duration::from_secs_f64(timeout.max(0.0));
    let mut status = None;
    let timed_out = loop {
        if terminated.load(Ordering::SeqCst) {
            process::kill_group(pgid);
            std::process::exit(143);
        }
        if status.is_none() {
            status = child.try_wait().map_err(|e| e.to_string())?;
        }
        if status.is_some() && closed.load(Ordering::SeqCst) {
            break false;
        }
        if Instant::now() >= end {
            break true;
        }
        thread::sleep(POLL);
    };
    if timed_out {
        process::kill_group(pgid);
        let _ = child.wait();
        let drained = Instant::now() + DRAIN;
        while !closed.load(Ordering::SeqCst) && Instant::now() < drained {
            thread::sleep(POLL);
        }
    }
    let mut all = output.lock().map(|o| o.clone()).unwrap_or_default();
    if timed_out {
        all.extend_from_slice(format!("\n{stopped}").as_bytes());
        return Ok((None, all));
    }
    Ok((status.map(process::code), all))
}
