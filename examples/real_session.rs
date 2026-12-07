//! Runs the flows in real Claude Code sessions, where `claude plugin test` does not reach: only the real
//! Claude Code starts the subagents. It spends tokens of the account logged in (the haiku model).
//!
//!     cargo run --example real_session -- [sum] [slow] [failure] [reopen]
//!
//! It exits with 0 when every case passes. It waits for the events the session writes, never for a
//! fixed time. With DEBUG=1 it shows every event.

use std::io::{BufRead as _, BufReader, Write as _};
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};
use std::{env, fs, thread};

use serde_json::{Value, json};

const ROOT: &str = env!("CARGO_MANIFEST_DIR");
/// How long each event may take.
const SECONDS: u64 = 240;

const FLOWS: &[(&str, &str)] = &[
    (
        "sum/machine.toml",
        r#"
format = 1
name = "sum"
version = 1
description = "Two subagents in parallel, between two command steps"

[states.split]
entry = true
kind = "command"
run = 'bash "$PRIME_FLOW_DIR/split.sh"'
outputs = { numbers = "list[int]" }
next = "double"

[states.double]
agent = { prompt = "double.md", model = "haiku" }
inputs = { number = "split.numbers" }
outputs = { doubled = "int" }
foreach = { over = "number", max = 2 }
retries = 1
next = "total"

[states.total]
kind = "command"
run = 'bash "$PRIME_FLOW_DIR/total.sh"'
inputs = { doubled = "double.doubled" }
outputs = { text = "text" }
"#,
    ),
    ("sum/split.sh", "printf '{\"numbers\": [20, 1]}'\n"),
    (
        "sum/total.sh",
        r#"# The inputs come on stdin, as {"doubled": [40, 2]}: their numbers are summed.
total=0
for n in $(tr -c '0-9' ' '); do
  total=$((total + n))
done
printf '{"text": "the total is %d"}' "$total"
"#,
    ),
    (
        "sum/double.md",
        r#"
This checks how a delivery of the wrong type is refused. Do exactly two things, in this order:

1. Call the deliver tool with `doubled` set to the text "many", which is not a number. It is refused.
2. Call the deliver tool again with `doubled` set to the whole number {{number}} times 2.

Use no other tool.
"#,
    ),
    (
        "slow/machine.toml",
        r#"
format = 1
name = "slow"
version = 1
description = "A subagent that takes long until the file `go` exists"

[states.count]
entry = true
kind = "command"
run = 'bash "$PRIME_FLOW_DIR/count.sh"'
outputs = { times = "int" }
next = "work"

[states.work]
agent = { prompt = "work.md", model = "haiku" }
inputs = { times = "count.times" }
outputs = { text = "text" }
"#,
    ),
    (
        "slow/count.sh",
        "printf x >> counted.txt\nprintf '{\"times\": %d}' \"$(( $(wc -c < counted.txt) ))\"\n",
    ),
    (
        "slow/work.md",
        r#"
Run the command `sh work.sh` once, in the foreground, with the Bash tool. Then deliver `text` with the word
it prints.
"#,
    ),
    (
        "failure/machine.toml",
        r#"
format = 1
name = "failure"
version = 1
description = "A command step that needs a file"

[states.read]
entry = true
kind = "command"
run = 'bash "$PRIME_FLOW_DIR/read.sh"'
outputs = { text = "text" }
"#,
    ),
    (
        "failure/read.sh",
        "set -e\ntext=$(cat missing.txt)\nprintf '{\"text\": \"the file says %s\"}' \"$text\"\n",
    ),
];
const WORK: &str = "[ -f go ] || sleep 600\necho pineapple\n";
/// It writes that it ran, and takes as long as the file `hold` exists: it ends by itself when the
/// folder is deleted.
const GATE: &str = "echo x >> checked.txt\nwhile [ -f hold ]; do sleep 1; done\n";

/// How /prime says that autonomous mode is off.
const OFF: [&str; 3] = ["off", "desligado", "apagado"];

/// How /flow says each status, in the languages of the mod.
fn status_words(status: &str) -> &'static [&'static str] {
    match status {
        "paused" => &["paused", "pausado", "en pausa"],
        "stopped" => &["stopped", "parado", "detenido"],
        _ => &["completed", "concluído", "completado"],
    }
}

type Failure = String;

static TERMINATED: LazyLock<Arc<AtomicBool>> = LazyLock::new(|| Arc::new(AtomicBool::new(false)));

fn stopped() -> bool {
    TERMINATED.load(Ordering::SeqCst)
}

/// A Claude Code session that takes messages while it works.
struct Session {
    id: Option<String>,
    seen: Vec<Value>,
    events: Receiver<Option<Value>>,
    process: Child,
    stdin: Option<ChildStdin>,
}

impl Session {
    fn new(folder: &Path, options: &[String]) -> Result<Self, Failure> {
        let (reader, writer) = std::io::pipe().map_err(|e| e.to_string())?;
        let mut process = Command::new("claude")
            .args(["-p", "--plugin-dir", ROOT, "--model", "haiku"])
            .args([
                "--input-format",
                "stream-json",
                "--output-format",
                "stream-json",
            ])
            .args(["--verbose", "--allowedTools", "Bash(sh work.sh)"])
            .args(options)
            .current_dir(folder)
            .process_group(0)
            .stdin(Stdio::piped())
            .stdout(writer.try_clone().map_err(|e| e.to_string())?)
            .stderr(writer)
            .spawn()
            .map_err(|e| format!("could not start claude: {e}"))?;
        let stdin = process.stdin.take();
        let (sender, events) = channel();
        thread::spawn(move || {
            let debug = env::var_os("DEBUG").is_some();
            for line in BufReader::new(reader).lines() {
                let Ok(line) = line else { break };
                if debug {
                    let shown: String = line.chars().take(1500).collect();
                    println!("{}", shown.trim_end());
                }
                if let Ok(event) = serde_json::from_str::<Value>(&line) {
                    let _ = sender.send(Some(event));
                }
            }
            let _ = sender.send(None);
        });
        Ok(Self {
            id: None,
            seen: Vec::new(),
            events,
            process,
            stdin,
        })
    }

    /// The next event that `accepts`.
    fn wait(&mut self, what: &str, accepts: impl Fn(&Value) -> bool) -> Result<Value, Failure> {
        let end = Instant::now() + Duration::from_secs(SECONDS);
        loop {
            if stopped() {
                return Err(format!("stopped while waiting for {what}"));
            }
            let left = end.saturating_duration_since(Instant::now());
            let event = match self
                .events
                .recv_timeout(left.min(Duration::from_millis(200)))
            {
                Ok(Some(event)) => event,
                Ok(None) | Err(RecvTimeoutError::Disconnected) => {
                    return Err(format!("the session ended before {what}"));
                }
                Err(RecvTimeoutError::Timeout) if left.is_zero() => {
                    return Err(format!("no sign of {what} in {SECONDS} seconds"));
                }
                Err(RecvTimeoutError::Timeout) => continue,
            };
            if let Some(id) = event["session_id"].as_str() {
                self.id = Some(id.to_string());
            }
            self.seen.push(event.clone());
            if accepts(&event) {
                return Ok(event);
            }
        }
    }

    fn send(&mut self, text: &str) -> Result<(), Failure> {
        let message = json!({ "type": "user", "message": { "role": "user", "content": text } });
        let stdin = self.stdin.as_mut().ok_or("the session has no stdin")?;
        writeln!(stdin, "{message}")
            .and_then(|()| stdin.flush())
            .map_err(|e| format!("could not send {text}: {e}"))
    }

    /// Sends a command of the mod and gives back its answer.
    fn command(&mut self, text: &str) -> Result<String, Failure> {
        self.send(text)?;
        let answer = self.wait(&format!("the answer of {text}"), |e| {
            e["type"] == "result" && e["num_turns"] == 0
        })?;
        Ok(answer["result"].as_str().unwrap_or_default().to_string())
    }

    fn started(&mut self) -> Result<String, Failure> {
        let event = self.wait("a subagent", |e| e["subtype"] == "task_started")?;
        Ok(event["task_id"].as_str().unwrap_or_default().to_string())
    }

    fn ended(&mut self, task: &str) -> Result<Value, Failure> {
        let is_end = |e: &Value| e["subtype"] == "task_notification" && e["task_id"] == task;
        // It can come before the answer of the command that ended it.
        if let Some(event) = self.seen.iter().find(|e| is_end(e)) {
            return Ok(event.clone());
        }
        self.wait("the end of the subagent", is_end)
    }

    /// The flow is no longer running: the mod clears its status line.
    fn idle(&mut self) -> Result<(), Failure> {
        self.wait("the end of the flow", |e| {
            e["subtype"] == "ui_status" && e["plugin"] == "prime" && !truthy(&e["text"])
        })
        .map(|_| ())
    }

    /// The result reached the conversation, and Claude answered about it.
    fn told(&mut self, text: &str) -> Result<(), Failure> {
        self.wait(&format!("{text:?} in the conversation"), |e| {
            e["type"] == "result"
                && truthy(&e["num_turns"])
                && e["result"].as_str().is_some_and(|r| r.contains(text))
        })
        .map(|_| ())
    }

    fn expect(&mut self, status: &str) -> Result<(), Failure> {
        let answer = self.command("/flow")?;
        let first = answer.lines().next().unwrap_or_default();
        if status_words(status).iter().any(|w| first.contains(w)) {
            Ok(())
        } else {
            Err(format!("/flow should say {status}, and said: {answer}"))
        }
    }

    fn end(&mut self, signal: &str) {
        let group = format!("-{}", self.process.id());
        let kill = |signal: &str| {
            let _ = Command::new("/bin/kill")
                .args([&format!("-{signal}"), "--", &group])
                .stderr(Stdio::null())
                .status();
        };
        kill(signal);
        let end = Instant::now() + Duration::from_secs(20);
        while Instant::now() < end && matches!(self.process.try_wait(), Ok(None)) {
            thread::sleep(Duration::from_millis(100));
        }
        kill("KILL");
        let _ = self.process.wait();
        self.stdin = None;
    }
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|n| n != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

/// Opens the sessions of a case, and ends them all at the end.
struct Sessions {
    folder: PathBuf,
    open: Vec<Session>,
}

impl Sessions {
    fn open(&mut self, options: &[&str]) -> Result<usize, Failure> {
        let options: Vec<String> = options.iter().map(ToString::to_string).collect();
        self.open.push(Session::new(&self.folder, &options)?);
        Ok(self.open.len() - 1)
    }
}

/// Two subagents in parallel: a wrong delivery is refused, the right one needs no permission.
fn sum_case(all: &mut Sessions) -> Result<(), Failure> {
    let i = all.open(&[])?;
    let s = &mut all.open[i];
    s.command("/flow approve sum")?;
    s.command("/flow run sum")?;
    let answers = std::cell::RefCell::new(Vec::new());
    s.wait("the total 42 in the conversation", |event| {
        if event["type"] == "user"
            && let Some(content) = event["message"]["content"].as_array()
        {
            answers.borrow_mut().extend(
                content
                    .iter()
                    .filter(|c| c["type"] == "tool_result")
                    .cloned(),
            );
        }
        event["type"] == "result"
            && truthy(&event["num_turns"])
            && event["result"].as_str().is_some_and(|r| r.contains("42"))
    })?;
    let answers = answers.into_inner();
    let refused: Vec<&Value> = answers.iter().filter(|a| truthy(&a["is_error"])).collect();
    if refused.len() != 2 || !json!(refused).to_string().contains("doubled") || answers.len() != 4 {
        return Err(format!(
            "two deliveries should be refused and two accepted: {}",
            json!(answers)
        ));
    }
    s.expect("completed")
}

/// /flow stop ends the subagent.
fn slow_case(all: &mut Sessions) -> Result<(), Failure> {
    let i = all.open(&[])?;
    let s = &mut all.open[i];
    s.command("/flow approve slow")?;
    s.command("/flow run slow")?;
    let task = s.started()?;
    s.command("/flow stop")?;
    let status = s.ended(&task)?["status"].clone();
    if status != "stopped" {
        return Err(format!("the subagent ended as {status}"));
    }
    s.expect("stopped")
}

/// A step that fails pauses the flow, and /flow resume ends it.
fn failure_case(all: &mut Sessions) -> Result<(), Failure> {
    let folder = all.folder.clone();
    let i = all.open(&[])?;
    let s = &mut all.open[i];
    s.command("/flow approve failure")?;
    s.command("/flow run failure")?;
    s.idle()?;
    s.expect("paused")?;
    write(&folder.join("missing.txt"), "pineapple")?;
    s.command("/flow resume")?;
    s.told("pineapple")?;
    s.expect("completed")
}

fn write(file: &Path, text: &str) -> Result<(), Failure> {
    fs::write(file, text).map_err(|e| format!("{}: {e}", file.display()))
}

fn wait_for(file: &Path, text: &str) -> Result<(), Failure> {
    let end = Instant::now() + Duration::from_secs(SECONDS);
    while fs::read_to_string(file).ok().as_deref() != Some(text) {
        if Instant::now() > end || stopped() {
            return Err(format!("{} should have {text:?}", file.display()));
        }
        thread::sleep(Duration::from_millis(100));
    }
    Ok(())
}

/// The session ends halfway: opened again, the objective and the gates are there, nothing runs by
/// itself, and /flow resume runs only what was missing.
fn reopen_case(all: &mut Sessions) -> Result<(), Failure> {
    let folder = all.folder.clone();
    for signal in ["TERM", "KILL"] {
        for name in ["counted.txt", "go", "checked.txt", "hold"] {
            let _ = fs::remove_file(folder.join(name));
        }
        let i = all.open(&[])?;
        let s = &mut all.open[i];
        s.command("/objective write the report")?;
        s.command("/gate true")?;
        s.command("/gate --minutes 15 sh gate.sh")?;
        s.command("/gate false")?;
        s.command("/gate remove 3")?;
        s.command("/gate run")?;
        s.command("/flow approve slow")?;
        s.command("/flow run slow")?;
        s.started()?;
        s.command("/autonomous")?;
        write(&folder.join("hold"), "")?;
        s.send("/gate run")?;
        wait_for(&folder.join("checked.txt"), "x\nx\n")?;
        s.end(signal);
        let id = s.id.clone().ok_or("the session gave no id")?;
        let _ = fs::remove_file(folder.join("hold"));

        let i = all.open(&[])?;
        let other = &mut all.open[i];
        let answer = other.command("/prime")?;
        if answer.contains("report") || answer.contains("gate.sh") {
            return Err(format!(
                "another session has what is of the first: {answer}"
            ));
        }
        other.end("TERM");

        let i = all.open(&["--resume", &id])?;
        let s = &mut all.open[i];
        s.expect("paused")?;
        let answer = s.command("/prime")?;
        let lines: Vec<&str> = answer.lines().collect();
        let gates: Vec<&str> = lines
            .iter()
            .copied()
            .filter(|l| l.chars().next().is_some_and(|c| c.is_ascii_digit()))
            .collect();
        // The gate that was running when the session ended has no result.
        let right = lines
            .first()
            .is_some_and(|l| l.ends_with(": write the report"))
            && gates.len() == 2
            && gates[0] == "1. ✓ true"
            && gates[1].starts_with("2. · sh gate.sh (")
            && lines
                .last()
                .is_some_and(|l| OFF.iter().any(|off| l.ends_with(off)));
        if !right {
            return Err(format!("/prime in the session opened again said: {answer}"));
        }
        if fs::read_to_string(folder.join("checked.txt")).unwrap_or_default() != "x\nx\n" {
            return Err("a gate ran by itself".into());
        }
        s.command("/objective clear")?;
        s.command("/gate clear")?;
        write(&folder.join("go"), "")?;
        s.command("/flow resume")?;
        s.told("pineapple")?;
        s.expect("completed")?;
        if fs::read_to_string(folder.join("counted.txt")).unwrap_or_default() != "x" {
            return Err("the first step ran again".into());
        }
        s.end("TERM");
        let id = s.id.clone().unwrap_or(id);
        let i = all.open(&["--resume", &id])?;
        let s = &mut all.open[i];
        let answer = s.command("/prime")?;
        if answer.contains("report") || answer.contains("gate.sh") {
            return Err(format!("what was removed came back: {answer}"));
        }
        s.end("TERM");
    }
    Ok(())
}

type Case = fn(&mut Sessions) -> Result<(), Failure>;

const CASES: [(&str, Case); 4] = [
    ("sum", sum_case),
    ("slow", slow_case),
    ("failure", failure_case),
    ("reopen", reopen_case),
];

/// What the sessions of this folder left: conversations, runs and approvals. The copy of the
/// objective and the gates is in a file shared with other sessions: `reopen` takes its own away with
/// /objective clear and /gate clear, and after a failure one stays there until newer sessions push
/// it out.
fn clean(folder: &Path) {
    let config = env::var_os("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| home().join(".claude"));
    let data = config.join("plugins").join("data").join("prime-inline");
    let name = folder
        .file_name()
        .map(|n| n.to_string_lossy().replace('_', "-"))
        .unwrap_or_default();
    let listed = |dir: PathBuf| -> Vec<PathBuf> {
        fs::read_dir(dir)
            .map(|l| l.filter_map(Result::ok).map(|e| e.path()).collect())
            .unwrap_or_default()
    };
    for conversation in listed(config.join("projects")) {
        let matches = conversation
            .file_name()
            .is_some_and(|n| n.to_string_lossy().ends_with(&format!("-{name}")));
        if matches && !name.is_empty() {
            let _ = fs::remove_dir_all(conversation);
        }
    }
    let folder_text = folder.to_string_lossy();
    for run in listed(data.join("runs")) {
        if fs::read_to_string(run.join("state.json")).is_ok_and(|s| s.contains(&*folder_text)) {
            let _ = fs::remove_dir_all(run);
        }
    }
    let inside = folder.strip_prefix("/").unwrap_or(folder);
    if !inside.as_os_str().is_empty() {
        let _ = fs::remove_dir_all(data.join("approved").join(inside));
        let _ = fs::remove_dir_all(folder);
    }
}

fn home() -> PathBuf {
    env::var_os("HOME").map(PathBuf::from).unwrap_or_default()
}

fn run(case: Case) -> Result<(), Failure> {
    let folder = tempfile::Builder::new()
        .prefix("prime-real-session-")
        .tempdir()
        .map_err(|e| e.to_string())?
        .keep();
    let folder = folder.canonicalize().unwrap_or(folder);
    let mut sessions = Sessions {
        folder: folder.clone(),
        open: Vec::new(),
    };
    let result = (|| {
        write(&folder.join("work.sh"), WORK)?;
        write(&folder.join("gate.sh"), GATE)?;
        for (path, text) in FLOWS {
            let file = folder.join(".claude").join("flows").join(path);
            if let Some(parent) = file.parent() {
                fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            write(&file, text.trim_start())?;
        }
        case(&mut sessions)
    })();
    for session in &mut sessions.open {
        session.end("TERM");
    }
    clean(&folder);
    result
}

fn on_path(program: &str) -> bool {
    env::var_os("PATH")
        .is_some_and(|path| env::split_paths(&path).any(|dir| dir.join(program).is_file()))
}

fn main() {
    // A stop ends the case at its next wait, and what it opened is cleaned up.
    if let Err(e) =
        signal_hook::flag::register(signal_hook::consts::SIGTERM, Arc::clone(&TERMINATED))
    {
        eprintln!("could not watch SIGTERM: {e}");
    }

    let asked: Vec<String> = env::args().skip(1).collect();
    let names: Vec<String> = if asked.is_empty() {
        CASES.iter().map(|(n, _)| n.to_string()).collect()
    } else {
        asked
    };
    let unknown: Vec<&str> = names
        .iter()
        .map(String::as_str)
        .filter(|n| !CASES.iter().any(|(c, _)| c == n))
        .collect();
    if !unknown.is_empty() {
        let known: Vec<&str> = CASES.iter().map(|(n, _)| *n).collect();
        exit(&format!(
            "There is no case {}. Use: {}",
            unknown.join(", "),
            known.join(", ")
        ));
    }
    if !on_path("claude") {
        exit("The claude command is missing. Install Claude Code: https://code.claude.com/docs");
    }
    let logged_in = Command::new("claude")
        .args(["auth", "status"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    if !logged_in {
        exit("Claude Code has no login here. Run: claude auth login");
    }
    let mut failed = Vec::new();
    for name in &names {
        let Some((_, case)) = CASES.iter().find(|(c, _)| c == name) else {
            continue;
        };
        let start = Instant::now();
        match run(*case) {
            Ok(()) => println!("{name}: passed in {} s", start.elapsed().as_secs()),
            Err(failure) => {
                failed.push(name.as_str());
                println!("{name}: FAILED. {failure}");
            }
        }
        if stopped() {
            std::process::exit(143);
        }
    }
    if !failed.is_empty() {
        exit(&format!("Failed: {}", failed.join(", ")));
    }
}

fn exit(message: &str) -> ! {
    eprintln!("{message}");
    std::process::exit(1);
}
