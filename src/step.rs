//! `prime step`: runs one command step of a flow, with a time limit.
//!
//! In:  the action of the flow, `{type, key, command, dir, inputs, cwd, pid, timeout}`, and `language`
//! Out: `{values}`, or `{error}` (with `timed_out: true` when it ran out of time)
//!
//! The command runs in bash, in the folder of the project, with the inputs as JSON on stdin and
//! `PRIME_FLOW_DIR` set to the folder of the flow. It prints a JSON object with its outputs.

use std::fs;
use std::io::{Read as _, Seek as _, SeekFrom, Write as _};
use std::os::unix::process::CommandExt as _;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use prime_format::say;
use serde_json::{Value, json};

use crate::process::{self, POLL};

const MAX_ERROR: usize = 1500;

pub fn main(request: Value) -> Result<Value, String> {
    let text = |key: &str| {
        request[key]
            .as_str()
            .map(str::to_string)
            .ok_or(format!("the request has no {key}"))
    };
    let (command, dir, cwd) = (text("command")?, text("dir")?, text("cwd")?);
    let pid_file = PathBuf::from(text("pid")?);
    let timeout = request["timeout"]
        .as_f64()
        .ok_or("the request has no timeout")?;
    let inputs = serde_json::to_vec(&request["inputs"]).map_err(|e| e.to_string())?;

    let terminated = Arc::new(AtomicBool::new(false));
    signal_hook::flag::register(signal_hook::consts::SIGTERM, Arc::clone(&terminated))
        .map_err(|e| format!("could not watch SIGTERM: {e}"))?;
    // Files, not pipes: a process the command left behind would keep a pipe open.
    let mut output = tempfile::tempfile().map_err(|e| e.to_string())?;
    let mut errors = tempfile::tempfile().map_err(|e| e.to_string())?;
    let mut child = Command::new("/bin/bash")
        .args(["-c", &command])
        .current_dir(&cwd)
        .env("PRIME_FLOW_DIR", &dir)
        .process_group(0)
        .stdin(Stdio::piped())
        .stdout(output.try_clone().map_err(|e| e.to_string())?)
        .stderr(errors.try_clone().map_err(|e| e.to_string())?)
        .spawn()
        .map_err(|e| format!("{cwd}: {e}"))?;
    let pgid = child.id();
    let cleanup = || {
        process::kill_group(pgid);
        let _ = fs::remove_file(&pid_file);
    };
    if let Err(e) = fs::write(&pid_file, pgid.to_string()) {
        cleanup();
        return Err(format!("{}: {e}", pid_file.display()));
    }
    // A command that does not read its stdin must not hold the step.
    if let Some(mut stdin) = child.stdin.take() {
        thread::spawn(move || {
            let _ = stdin.write_all(&inputs);
        });
    }
    let end = Instant::now() + Duration::from_secs_f64(timeout.max(0.0));
    let status = loop {
        if terminated.load(Ordering::SeqCst) {
            cleanup();
            std::process::exit(143);
        }
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if Instant::now() < end => thread::sleep(POLL),
            Ok(None) => break None,
            Err(e) => {
                cleanup();
                return Err(e.to_string());
            }
        }
    };
    // What the command left behind ends with it.
    cleanup();
    let _ = child.wait();
    let Some(status) = status else {
        let error =
            say!("ran past {} s", "passou de {} s", "pasó de {} s"; process::seconds(timeout));
        return Ok(json!({ "error": error, "timed_out": true }));
    };
    let read = |file: &mut fs::File| -> Vec<u8> {
        let mut data = Vec::new();
        let _ = file.seek(SeekFrom::Start(0));
        let _ = file.read_to_end(&mut data);
        data
    };
    let (printed, errors) = (read(&mut output), read(&mut errors));
    let errors = String::from_utf8_lossy(&errors);
    let errors = process::last_chars(errors.trim_end(), MAX_ERROR);
    let code = process::code(status);
    if code != 0 {
        let error = say!(
            "exited with {code}: {errors}",
            "terminou com {code}: {errors}",
            "terminó con {code}: {errors}"
        );
        return Ok(json!({ "error": error }));
    }
    match serde_json::from_slice::<Value>(&printed) {
        Ok(values @ Value::Object(_)) => Ok(json!({ "values": values })),
        _ => {
            let error = say!(
                "exited with 0 but did not print a JSON object on stdout: {errors}",
                "terminou com 0 mas não imprimiu um objeto JSON no stdout: {errors}",
                "terminó con 0 pero no imprimió un objeto JSON en stdout: {errors}"
            );
            Ok(json!({ "error": error.trim_end_matches([':', ' ']) }))
        }
    }
}
