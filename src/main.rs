//! The program of the mod: `prime <subcommand>`, one JSON request on stdin, one JSON response on
//! stdout. On a failure of its own it writes the reason on stderr and exits with 1.
//!
//! The bootstrap `scripts/prime` sets `PRIME_ROOT` (the folder of the mod), `PRIME_DATA` (its data
//! folder) and `PRIME` (this program).

mod approval;
mod compare;
mod flow;
mod gate;
mod library;
mod metrics;
mod process;
mod run;
mod split;
mod step;
mod text;

use std::io::{Read as _, Write as _};
use std::path::PathBuf;

use prime_format::language;
use serde_json::Value;

const USAGE: &str =
    "use: prime flow | gate | step | metrics | split-changes, with the request on stdin";

fn main() {
    let command = std::env::args().nth(1).unwrap_or_default();
    let result = match command.as_str() {
        "flow" => request().map(flow::main),
        "gate" => request().and_then(gate::main),
        "step" => request().and_then(step::main),
        "metrics" => request().and_then(metrics::main),
        "split-changes" => request().and_then(split::main),
        _ => Err(USAGE.to_string()),
    };
    let wrote = result.and_then(|response| {
        let mut output = std::io::stdout();
        serde_json::to_writer(&mut output, &response)
            .map_err(std::io::Error::from)
            .and_then(|()| output.flush())
            .map_err(|e| format!("could not write the response: {e}"))
    });
    if let Err(error) = wrote {
        eprintln!("prime {command}: {error}");
        std::process::exit(1);
    }
}

/// The request, with its language chosen for every text that follows.
fn request() -> Result<Value, String> {
    let mut input = String::new();
    std::io::stdin()
        .read_to_string(&mut input)
        .map_err(|e| format!("could not read the request: {e}"))?;
    let request: Value =
        serde_json::from_str(&input).map_err(|e| format!("invalid request: {e}"))?;
    language::choose(request["language"].as_str().unwrap_or_default());
    Ok(request)
}

fn folder(name: &str) -> Result<PathBuf, String> {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| format!("{name} is not set; run the program through scripts/prime"))
}

/// The data folder of the mod: runs, approvals and metrics.
fn data() -> Result<PathBuf, String> {
    folder("PRIME_DATA")
}

/// The folder of the mod, with `flows/` and `.claude-plugin/plugin.json`.
fn root() -> Result<PathBuf, String> {
    folder("PRIME_ROOT")
}
