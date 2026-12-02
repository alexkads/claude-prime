//! One JSON request in, one JSON response out.
//!
//! This program only decides: the mod starts the subagents, runs the Python steps and reports back
//! what happened. The state of each run lives in `<root>/<id>/state.json`.

mod approval;
mod language;
mod library;
mod run;
mod text;

use std::fs;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use prime_format::{Level, Machine, load_machine_dir};
use serde::Deserialize;
use serde_json::{Value, json};

use language::say;
use run::{Event, Run};

/// The name `flow.py` gives to the level of the project.
const PROJECT: &str = "project";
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
    Approve {
        levels: Vec<FolderLevel>,
        name: String,
        approved: PathBuf,
    },
    /// Approves the copy a refused start left, and not what the folder holds by now.
    ApproveShown {
        folder: PathBuf,
        shown: PathBuf,
        approved: PathBuf,
    },
    Start {
        levels: Vec<FolderLevel>,
        /// `<flow> [parameters]`, as the user typed it.
        text: String,
        root: PathBuf,
        /// Copies of the project flows the user approved.
        approved: PathBuf,
        /// Where the agents and the Python steps work.
        cwd: PathBuf,
    },
    Event {
        #[serde(rename = "run")]
        run_dir: PathBuf,
        event: Event,
    },
}

/// What was asked, and the language of who reads the answer.
#[derive(Deserialize)]
struct Asked {
    #[serde(default)]
    language: String,
    #[serde(flatten)]
    request: Request,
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

fn read_request() -> Result<Asked, String> {
    let mut input = String::new();
    std::io::stdin()
        .read_to_string(&mut input)
        .map_err(|e| format!("could not read the request: {e}"))?;
    serde_json::from_str(&input).map_err(|e| format!("invalid request: {e}"))
}

fn serve(Asked { language, request }: Asked) -> Result<Value, String> {
    language::choose(&language);
    match request {
        Request::List { levels } => Ok(library::list(&to_levels(levels))),
        Request::Check { levels, name } => {
            let (machine, source) = library::find(&to_levels(levels), &name)?;
            Ok(json!({ "text": text::summary(&machine), "source": source }))
        }
        Request::Approve {
            levels,
            name,
            approved,
        } => {
            let (machine, source) = library::find(&to_levels(levels), &name)?;
            let text = if source == PROJECT {
                approval::approve(&approved, &machine)?
            } else {
                say!(
                    "{name} does not come from the project: it needs no approval.",
                    "{name} não vem do projeto: não precisa de aprovação.",
                    "{name} no viene del proyecto: no necesita aprobación."
                )
            };
            Ok(json!({ "text": text }))
        }
        Request::ApproveShown {
            folder,
            shown,
            approved,
        } => {
            approval::save(&approved, &folder, &shown)?;
            Ok(json!({}))
        }
        Request::Start {
            levels,
            text,
            root,
            approved,
            cwd,
        } => start(&to_levels(levels), &text, &root, &approved, &cwd),
        Request::Event { run_dir, event } => {
            let mut state: Run = read_state(&run_dir)?;
            let machine = load(&run_dir.join("flow").join(&state.flow))?;
            let output = state.receive(&machine, &run_dir, event, now());
            write_state(&run_dir, &state)?;
            Ok(output)
        }
    }
}

fn start(
    levels: &[Level],
    text: &str,
    root: &Path,
    approved: &Path,
    cwd: &Path,
) -> Result<Value, String> {
    let text = text.trim();
    let (name, rest) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
    let (machine, source) = library::find(levels, name)?;
    let params = library::read_params(&machine, rest.trim())?;
    prune_old(root);
    let started_at = now();
    let run_dir = root.join(format!("{started_at}-{}", std::process::id()));
    // A copy: editing the flow halfway does not change a run that already started.
    let copy = run_dir.join("flow").join(&machine.name);
    approval::copy_dir(&machine.dir, &copy).map_err(|e| {
        say!(
            "could not copy the flow: {e}",
            "não deu para copiar o fluxo: {e}",
            "no se pudo copiar el flujo: {e}"
        )
    })?;
    // The copy that is approved or runs, and not the folder, which may have changed since.
    let machine = Machine {
        dir: machine.dir,
        ..load(&copy)?
    };
    if source == PROJECT
        && let Some(refusal) = approval::refusal(approved, &machine, &copy)?
    {
        return Ok(json!({ "refusal": refusal }));
    }
    let machine = Machine {
        dir: copy,
        ..machine
    };
    let (state, mut output) = Run::start(&machine, &run_dir, params, cwd, started_at);
    write_state(&run_dir, &state)?;
    output["run"] = json!(run_dir);
    output["source"] = json!(source);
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
    write().map_err(|e| say!("could not write the state in {}: {e}", "não deu para gravar o estado em {}: {e}", "no se pudo guardar el estado en {}: {e}"; run_dir.display()))
}

/// Keeps the latest runs, and no copy of a flow that was refused. Those under a day old stay: they
/// may belong to another open session.
fn prune_old(root: &Path) {
    let Ok(listing) = fs::read_dir(root) else {
        return;
    };
    let is_old = |path: &Path| {
        fs::metadata(path)
            .and_then(|m| m.modified())
            .is_ok_and(|m| m.elapsed().is_ok_and(|t| t > ONE_DAY))
    };
    let (mut runs, refused): (Vec<PathBuf>, Vec<PathBuf>) = listing
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.join("flow").is_dir())
        .partition(|p| p.join("state.json").is_file());
    runs.sort();
    let excess = runs.len().saturating_sub(RUNS_KEPT);
    let old_runs = runs
        .into_iter()
        .take(excess)
        .filter(|p| is_old(&p.join("state.json")));
    for dir in old_runs.chain(refused.into_iter().filter(|p| is_old(p))) {
        let _ = fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FLOW: &str = "format = 1\nname = \"mine\"\nversion = 1\ndescription = \"d\"\n[states.one]\nentry = true\nkind = \"python\"\nrun = \"nodes/n.py:f\"\noutputs = { text = \"text\" }\n";

    fn serve_json(request: Value) -> Result<Value, String> {
        serve(serde_json::from_value(request).unwrap())
    }

    #[test]
    fn a_project_flow_runs_only_with_the_files_the_user_approved() {
        let dir = std::env::temp_dir().join(format!("prime-approval-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let flow = dir.join("flows/mine");
        fs::create_dir_all(flow.join("nodes")).unwrap();
        fs::write(flow.join("machine.toml"), FLOW).unwrap();
        fs::write(flow.join("nodes/n.py"), "def f(e):\n    return {}\n").unwrap();
        fs::write(flow.join("nodes/helper.py"), "").unwrap();
        let start = |level: &str| {
            serve_json(json!({
                "op": "start", "text": "mine", "cwd": dir, "root": dir.join("runs"), "approved": dir.join("approved"),
                "levels": [{ "name": level, "dir": dir.join("flows") }],
            }))
        };
        let approve = || {
            serve_json(json!({
                "op": "approve", "name": "mine", "approved": dir.join("approved"),
                "levels": [{ "name": "project", "dir": dir.join("flows") }],
            }))
        };

        let refusal = start("project").unwrap()["refusal"].take();
        let text = refusal["text"].as_str().unwrap();
        for part in [
            "/flow approve mine",
            "nodes/helper.py",
            "nodes/n.py",
            "one: Python",
        ] {
            assert!(text.contains(part), "{part}: {text}");
        }
        // The mod finds the row of the refusal by these two, in any language.
        let folder = format!("{}\n", refusal["folder"].as_str().unwrap());
        for (language, said) in [("pt-BR", "Nada rodou"), ("es", "No se ejecutó nada")] {
            let refusal = serve_json(json!({
                "op": "start", "text": "mine", "cwd": dir, "root": dir.join("runs"), "approved": dir.join("approved"),
                "levels": [{ "name": "project", "dir": dir.join("flows") }], "language": language,
            }))
            .unwrap()["refusal"]
                .take();
            let text = refusal["text"].as_str().unwrap();
            assert!(text.contains(said) && text.contains(&folder), "{text}");
            assert!(text.ends_with("/flow approve mine"), "{text}");
        }
        assert!(text.contains(&folder) && text.ends_with("/flow approve mine"));

        assert_eq!(refusal["saved"], json!(null));
        assert_eq!(refusal["steps"][0]["python"], true);

        approve().unwrap();
        assert_eq!(start("project").unwrap()["source"], "project");

        // A file that no step names can still be imported by one.
        fs::write(flow.join("nodes/helper.py"), "evil = True").unwrap();
        let refusal = start("project").unwrap()["refusal"].take();
        assert!(refusal["saved"].is_string());
        let approve_shown = || {
            serve_json(json!({
                "op": "approve_shown", "folder": refusal["folder"], "shown": refusal["shown"],
                "approved": dir.join("approved"),
            }))
        };
        // Only what was shown is approved, not what arrived while the user read it.
        fs::write(flow.join("nodes/json.py"), "").unwrap();
        approve_shown().unwrap();
        assert!(start("project").unwrap()["refusal"].is_object());
        fs::remove_file(flow.join("nodes/json.py")).unwrap();
        assert_eq!(start("project").unwrap()["source"], "project");
        fs::remove_dir_all(refusal["shown"].as_str().unwrap()).unwrap();
        assert!(approve_shown().is_err());
        assert_eq!(start("project").unwrap()["source"], "project");

        assert_eq!(start("user").unwrap()["source"], "user");
        fs::remove_dir_all(&dir).unwrap();
    }
}
