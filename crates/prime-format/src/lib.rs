//! The format of a flow folder.
//!
//! A flow is a folder: `machine.toml` for the steps and how they connect, Markdown prompts, TOML rubrics
//! and any file its command steps use. This crate loads one ([`load_machine_dir`]) and checks every rule before anything
//! runs, binds the parameters of a run ([`bind_params`]), checks what each step delivers ([`Contract`])
//! and finds the flows of a list of folders ([`scan_library`]).
//!
//! It reads files and nothing else. Its texts are in the language of [`language::current`].

mod document;
mod duration;
mod emit;
mod graph;
pub mod language;
mod library;
mod limits;
mod load;
mod machine;
mod params;
mod paths;
mod suggest;
pub mod types;

pub use emit::Contract;
pub use library::{Level, Library, LibraryMachine, scan_library};
pub use limits::{MAX_COMMAND_CHARS, MAX_COMMAND_MS};
pub use load::{MACHINE_FILE, load_machine_dir};
pub use machine::{
    Agent, CommandCall, Diagnostic, FailurePolicy, Foreach, Input, Machine, Output, Param, Route,
    Rubric, RubricRule, RunSettings, State, Work,
};
pub use params::bind_params;
