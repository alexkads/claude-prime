use std::path::Path;

use serde_json::{Value, json};

use crate::{bind_params, load_machine_dir};

const MACHINE: &str = r#"format = 1
name = "review-loop"
version = 2
description = "Plan, judge twice, and route"

[params]
task = { type = "text" }
max_loc = { type = "int", default = 400 }

[run]
budget = "2h"
max_parallel = 3

[roles]
judge = { model = "opus" }

[types.finding]
severity = "enum(blocker, nit)"
at = "text"

[types.verdict]
decision = "enum(approve, rework)"
findings = "list[finding]"

[states.design]
entry = true
agent = { prompt = "prompts/design.md", model = "sonnet" }
inputs = { rework = "triage.rework?" }
outputs = { plan = "text" }
max_entries = 3
next = ["review-a", "review-b"]

[states.review-a]
agent = { role = "judge", prompt = "prompts/review.md", rubric = "rubrics/quality.toml", name = "judge-a" }
inputs = { plan = "design.plan" }
outputs = { verdict = "verdict" }
next = "triage"

[states.review-b]
agent = { role = "judge", prompt = "prompts/review.md", name = "judge-b" }
inputs = { plan = "design.plan" }
outputs = { verdict = "verdict" }
next = "triage"

[states.triage]
kind = "python"
run = "nodes/triage.py:decide"
join = ["review-a", "review-b"]
inputs = { a = "review-a.verdict", b = "review-b.verdict" }
outputs = { action = "enum(ship, rework)", rework = "list[finding]" }
route = { on = "action", ship = "ship", rework = "design" }

[states.ship]
agent = { prompt = "prompts/ship.md" }
inputs = { plan = "design.plan" }
outputs = { url = "text" }
"#;

const FILES: &[(&str, &str)] = &[
    ("prompts/_context.md", "Task: {{task}}\n"),
    (
        "prompts/design.md",
        "Write a plan under {{max_loc}} lines.\n\nRework: {{rework}}\n",
    ),
    ("prompts/review.md", "Review this plan:\n\n{{plan}}\n"),
    ("prompts/ship.md", "Ship {{plan}}.\n"),
    (
        "rubrics/quality.toml",
        "[[rule]]\nid = \"tests.unpinned\"\ncheck = \"Does a test fail without the fix?\"\ndefault = \"blocker\"\n",
    ),
    (
        "nodes/triage.py",
        "def decide(inputs):\n    return {\"action\": \"ship\", \"rework\": []}\n",
    ),
];

/// Text replacements, or (path, content) files.
type Edits<'a> = &'a [(&'a str, &'a str)];

fn write_dir(root: &Path, machine: &str, files: &[(&str, &str)]) {
    std::fs::write(root.join("machine.toml"), machine).unwrap();
    for (path, content) in files {
        let full = root.join(path);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(full, content).unwrap();
    }
}

/// Load the base machine with `edits` applied to machine.toml and
/// `extra` files written over the base ones; return the diagnostics.
fn problems(edits: &[(&str, &str)], extra: &[(&str, &str)]) -> Vec<String> {
    let dir = tempfile::tempdir().unwrap();
    let mut machine = MACHINE.to_string();
    for (old, new) in edits {
        assert!(machine.contains(old), "the base machine has no {old:?}");
        machine = machine.replacen(old, new, 1);
    }
    write_dir(dir.path(), &machine, FILES);
    write_dir(dir.path(), &machine, extra);
    match load_machine_dir(dir.path()) {
        Ok(_) => Vec::new(),
        Err(found) => found.iter().map(ToString::to_string).collect(),
    }
}

#[test]
fn the_base_machine_loads() {
    assert_eq!(problems(&[], &[]), [""; 0]);
    let file = (
        "outputs = { url = \"text\" }",
        "outputs = { url = \"file\" }",
    );
    assert_eq!(problems(&[file], &[]), [""; 0]);
}

#[test]
fn every_load_error_names_its_place() {
    let cases: &[(Edits, Edits, &str)] = &[
        (
            &[("format = 1", "format = 2")],
            &[],
            "machine.toml: format: format 2 is newer than this version reads",
        ),
        (
            &[("format = 1\n", "")],
            &[],
            "machine.toml: format: missing",
        ),
        (
            &[(
                "next = \"triage\"\n\n[states.review-b]",
                "nxt = \"triage\"\n\n[states.review-b]",
            )],
            &[],
            "unknown field `nxt`",
        ),
        (
            &[(
                "outputs = { url = \"text\" }",
                "outputs = { from = \"text\" }",
            )],
            &[],
            "outputs.from: output names are lowercase identifiers (a-z, 0-9, _) and not Python keywords",
        ),
        (
            &[(
                "outputs = { url = \"text\" }",
                "outputs = { url = \"Text\" }",
            )],
            &[],
            "states.ship.outputs.url: \"Text\" is not a type",
        ),
        (
            &[(
                "outputs = { url = \"text\" }",
                "outputs = { url = \"receipt\" }",
            )],
            &[],
            "states.ship.outputs.url: unknown type \"receipt\"",
        ),
        (
            &[(
                "role = \"judge\", prompt = \"prompts/review.md\", name = \"judge-b\"",
                "role = \"jduge\", prompt = \"prompts/review.md\", name = \"judge-b\"",
            )],
            &[],
            "states.review-b.agent.role: unknown role \"jduge\" (declared: judge)",
        ),
        (
            &[("prompts/ship.md", "prompts/missing.md")],
            &[],
            "states.ship.agent.prompt: cannot read prompts/missing.md",
        ),
        (
            &[("prompts/ship.md", "../ship.md")],
            &[],
            "\"../ship.md\" must be a relative path inside the machine directory",
        ),
        (
            &[("triage.py:decide", "triage.py:choose")],
            &[],
            "nodes/triage.py: no top-level def choose(...)",
        ),
        (
            &[("a = \"review-a.verdict\"", "a = \"review-a.verdikt\"")],
            &[],
            "states.triage.inputs.a: review-a has no output \"verdikt\" (it has: verdict)",
        ),
        (
            &[("a = \"review-a.verdict\"", "a = \"review-c.verdict\"")],
            &[],
            "states.triage.inputs.a: \"review-c.verdict\" names no state",
        ),
        (
            &[("rework = \"triage.rework?\"", "rework = \"triage.rework\"")],
            &[],
            "states.design.inputs.rework: an entry state's inputs must be optional",
        ),
        (
            &[(", rework = \"design\" }", " }")],
            &[],
            "states.triage.route: no route for rework",
        ),
        (
            &[(
                ", rework = \"design\" }",
                ", rework = \"design\", hold = \"ship\" }",
            )],
            &[],
            "states.triage.route.hold: \"hold\" is not a value of action",
        ),
        (
            &[("route = { on = \"action\"", "route = { on = \"rework\"")],
            &[],
            "a route switches on an enum or bool, not a list of finding objects",
        ),
        (
            &[(
                "next = \"triage\"\n\n[states.triage]",
                "next = \"ship\"\n\n[states.triage]",
            )],
            &[],
            "states.triage.join: review-b must name triage in its next",
        ),
        (
            &[(
                "join = [\"review-a\", \"review-b\"]",
                "join = [\"review-a\"]",
            )],
            &[],
            "states.review-b.next: triage joins review-a; add review-b to its join list",
        ),
        (
            &[(
                "next = [\"review-a\", \"review-b\"]",
                "next = [\"review-a\"]",
            )],
            &[],
            "states.review-b: unreachable",
        ),
        (
            &[],
            &[("prompts/ship.md", "Ship {{plann}}.\n")],
            "prompts/ship.md: states.ship: {{plann}} is neither a param nor an input of this state",
        ),
        (
            &[],
            &[("prompts/ship.md", "Ship {plan}.\n")],
            "prompts/ship.md: states.ship: {plan} has single braces; write {{plan}}",
        ),
        (
            &[("entry = true\n", "")],
            &[],
            "machine.toml: states: no entry state",
        ),
        (
            &[("budget = \"2h\"", "budget = \"2 hours\"")],
            &[],
            "machine.toml: run.budget: \"2 hours\" is not a duration",
        ),
        (
            &[],
            &[(
                "rubrics/quality.toml",
                "[[rule]]\nid = \"a\"\ncheck = \"b\"\ndefault = \"high\"\n",
            )],
            "rubrics/quality.toml: rule[0].default: \"high\" is not a severity",
        ),
        (
            &[],
            &[(
                "rubrics/quality.toml",
                "[[rule]]\nid = \"a\"\ncheck = \"Does {{nope}} hold?\"\ndefault = \"blocker\"\n",
            )],
            "rubrics/quality.toml: states.review-a: {{nope}} is neither a param nor an input of this state",
        ),
        (
            &[(
                "rework = \"list[finding]\" }",
                "rework = \"list[finding]\", report = \"file\" }",
            )],
            &[],
            "states.triage.outputs.report: a python state cannot return a file output",
        ),
        (
            &[("name = \"judge-b\"", "name = \"judge-a\"")],
            &[],
            "states.review-b.agent.name: \"judge-a\" already labels state \"review-a\"",
        ),
        (
            &[(
                "outputs = { url = \"text\" }",
                "outputs = { url = \"text?\" }",
            )],
            &[],
            "optional outputs are not supported yet",
        ),
        (
            &[(
                "outputs = { url = \"text\" }",
                "outputs = { url = \"list[file]\" }",
            )],
            &[],
            "machine.toml: states.ship.outputs.url: file ports inside a list or a record are not supported yet (url[])",
        ),
        (
            &[("at = \"text\"", "at = \"file\"")],
            &[],
            "machine.toml: states.review-a.outputs.verdict: file ports inside a list or a record are not supported yet (verdict.findings[].at)",
        ),
        (
            &[(
                "max_entries = 3\nnext",
                "max_entries = 3\nbudget = \"3h\"\nnext",
            )],
            &[],
            "states.design.budget: exceeds the run budget",
        ),
        (
            &[("default = 400", "default = \"400\"")],
            &[],
            "params.max_loc.default: expected an integer, got string \"400\"",
        ),
        (
            &[(
                "outputs = { url = \"text\" }",
                "outputs = { url = \"text\" }\nroute = { on = \"url\" }\nnext = \"design\"",
            )],
            &[],
            "a route needs at least one",
        ),
        (
            &[("at = \"text\"", "at = \"text\"\nnested = \"finding?\"")],
            &[],
            "types.finding: a record cannot contain itself",
        ),
    ];
    for (edits, extra, expected) in cases {
        let found = problems(edits, extra);
        assert!(
            found.iter().any(|problem| problem.contains(expected)),
            "expected {expected:?} in {found:#?}"
        );
    }
}

#[test]
fn the_parameters_are_checked() {
    let dir = tempfile::tempdir().unwrap();
    write_dir(dir.path(), MACHINE, FILES);
    let machine = load_machine_dir(dir.path()).unwrap();
    let render = |params: Value| -> Vec<String> {
        let Value::Object(params) = params else {
            unreachable!()
        };
        bind_params(&machine, &params)
            .unwrap_err()
            .iter()
            .map(ToString::to_string)
            .collect()
    };
    let given = json!({ "task": "t" });
    assert_eq!(
        json!(bind_params(&machine, given.as_object().unwrap()).unwrap()),
        json!({ "task": "t", "max_loc": 400 })
    );
    assert_eq!(
        render(json!({})),
        ["machine.toml: params.task: required: pass it when the flow starts (task=text)"]
    );
    assert_eq!(
        render(json!({"task": "t", "max_loc": "lots", "tsak": "t"})),
        [
            "machine.toml: params: unknown param \"tsak\" (declared: task, max_loc)",
            "machine.toml: params.max_loc: expected an integer, got string \"lots\"",
        ]
    );
}

/// A relative in-dir path that leaves the machine dir through a symlink is
/// refused before any text is read.
#[test]
#[cfg(unix)]
fn a_symlink_pointing_outside_the_dir_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let outside = dir.path().with_extension("secret");
    std::fs::write(&outside, "SECRET-OUTSIDE-THE-MACHINE-DIR {task}").unwrap();
    write_dir(dir.path(), MACHINE, FILES);
    let symlink = dir.path().join("prompts/design.md");
    std::fs::remove_file(&symlink).unwrap();
    std::os::unix::fs::symlink(&outside, &symlink).unwrap();
    match load_machine_dir(dir.path()) {
        Ok(_) => panic!("a symlink pointing outside the machine dir loaded"),
        Err(found) => {
            let lines: Vec<String> = found.iter().map(ToString::to_string).collect();
            assert!(
                lines
                    .iter()
                    .any(|line| line.contains("escapes the machine directory")),
                "the symlink must name its escape: {lines:?}"
            );
            for line in &lines {
                assert!(
                    !line.contains("SECRET-OUTSIDE"),
                    "the outside content must never be read: {line:?}"
                );
            }
        }
    }
}

/// The guard does not regress the missing-file report: a machine naming a
/// nonexistent file still reports the file, not a silent drop.
#[test]
fn a_missing_file_still_reports_its_own_diagnostic() {
    let lines = problems(
        &[(
            "prompt = \"prompts/design.md\"",
            "prompt = \"prompts/missing.md\"",
        )],
        &[],
    );
    assert!(
        lines.iter().any(|line| line.contains("prompts/missing.md")),
        "the missing file must be named: {lines:?}"
    );
}
