//! One JSON request in, one JSON response out.
//!
//! This program only decides: the mod starts the subagents, runs the Python steps and reports back
//! what happened. The state of each run lives in `<root>/<id>/state.json`.

mod library;
mod run;
mod text;

use std::fs;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use pa_factory::{Level, Machine, load_machine_dir};
use serde::Deserialize;
use serde_json::{Value, json};

use run::{Event, Run};

const RUNS_KEPT: usize = 20;
const ONE_DAY: Duration = Duration::from_secs(24 * 60 * 60);

#[derive(Deserialize)]
struct FolderLevel {
    name: String,
    dir: PathBuf,
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum Request {
    List {
        levels: Vec<FolderLevel>,
    },
    Check {
        levels: Vec<FolderLevel>,
        name: String,
    },
    Start {
        levels: Vec<FolderLevel>,
        /// `<flow> [parameters]`, as the user typed it.
        text: String,
        root: PathBuf,
        /// Where the agents and the Python steps work.
        cwd: PathBuf,
    },
    Event {
        #[serde(rename = "run")]
        run_dir: PathBuf,
        event: Event,
    },
}

fn main() {
    let response = read_request()
        .and_then(serve)
        .unwrap_or_else(|error| json!({ "error": error }));
    let mut output = std::io::stdout();
    let wrote = serde_json::to_writer(&mut output, &response)
        .map_err(std::io::Error::from)
        .and_then(|()| output.flush());
    if wrote.is_err() {
        std::process::exit(1);
    }
}

fn read_request() -> Result<Request, String> {
    let mut input = String::new();
    std::io::stdin()
        .read_to_string(&mut input)
        .map_err(|e| format!("could not read the request: {e}"))?;
    serde_json::from_str(&input).map_err(|e| format!("invalid request: {e}"))
}

fn serve(request: Request) -> Result<Value, String> {
    match request {
        Request::List { levels } => Ok(library::list(&to_levels(levels))),
        Request::Check { levels, name } => {
            let machine = library::find(&to_levels(levels), &name)?;
            Ok(json!({ "text": text::summary(&machine) }))
        }
        Request::Start {
            levels,
            text,
            root,
            cwd,
        } => start(&to_levels(levels), &text, &root, &cwd),
        Request::Event { run_dir, event } => {
            let mut state: Run = read_state(&run_dir)?;
            let machine = load(&run_dir.join("flow").join(&state.flow))?;
            let output = state.receive(&machine, &run_dir, event, now());
            write_state(&run_dir, &state)?;
            Ok(output)
        }
    }
}

fn start(levels: &[Level], text: &str, root: &Path, cwd: &Path) -> Result<Value, String> {
    let text = text.trim();
    let (name, rest) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
    let machine = library::find(levels, name)?;
    let params = library::read_params(&machine, rest.trim())?;
    prune_old(root);
    let started_at = now();
    let run_dir = root.join(format!("{started_at}-{}", std::process::id()));
    // A copy: editing the flow halfway does not change a run that already started.
    let copy = run_dir.join("flow").join(&machine.name);
    copy_dir(&machine.dir, &copy).map_err(|e| format!("could not copy the flow: {e}"))?;
    let machine = load(&copy)?;
    let (state, mut output) = Run::start(&machine, &run_dir, params, cwd, started_at);
    write_state(&run_dir, &state)?;
    output["run"] = json!(run_dir);
    Ok(output)
}

fn to_levels(levels: Vec<FolderLevel>) -> Vec<Level> {
    levels
        .into_iter()
        .map(|n| Level {
            source: n.name,
            dir: n.dir,
        })
        .collect()
}

fn load(dir: &Path) -> Result<Machine, String> {
    load_machine_dir(dir).map_err(|problems| library::join(&problems))
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

fn read_state(run_dir: &Path) -> Result<Run, String> {
    let path = run_dir.join("state.json");
    let text = fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))
}

fn write_state(run_dir: &Path, state: &Run) -> Result<(), String> {
    let write = || -> std::io::Result<()> {
        let new = run_dir.join("state.json.new");
        fs::write(&new, serde_json::to_vec_pretty(state)?)?;
        fs::rename(&new, run_dir.join("state.json"))
    };
    write().map_err(|e| format!("could not write the state in {}: {e}", run_dir.display()))
}

fn copy_dir(from: &Path, to: &Path) -> std::io::Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.path().is_dir() {
            if entry.file_name() != "__pycache__" {
                copy_dir(&entry.path(), &target)?;
            }
        } else {
            fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

/// Keeps the latest runs. Those under a day old stay: they may belong to another open session.
fn prune_old(root: &Path) {
    let Ok(listing) = fs::read_dir(root) else {
        return;
    };
    let mut dirs: Vec<PathBuf> = listing
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.join("state.json").is_file())
        .collect();
    dirs.sort();
    let excess = dirs.len().saturating_sub(RUNS_KEPT);
    for dir in dirs.into_iter().take(excess) {
        let old = fs::metadata(dir.join("state.json"))
            .and_then(|m| m.modified())
            .is_ok_and(|m| m.elapsed().is_ok_and(|t| t > ONE_DAY));
        if old {
            let _ = fs::remove_dir_all(&dir);
        }
    }
}
