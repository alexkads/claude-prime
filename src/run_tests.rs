use std::sync::atomic::{AtomicU32, Ordering};

use super::*;

const LOOP: &str = r#"
[states.make]
entry = true
agent = { prompt = "p.md", model = "haiku" }
inputs = { changes = "judge.changes?" }
outputs = { plan = "text" }
max_entries = 2
next = ["a", "b"]

[states.a]
agent = { prompt = "p.md" }
inputs = { plan = "make.plan" }
outputs = { score = "int" }
max_entries = 2
next = "judge"

[states.b]
agent = { prompt = "p.md" }
inputs = { plan = "make.plan" }
outputs = { score = "int" }
max_entries = 2
next = "judge"

[states.judge]
kind = "command"
run = "sh nodes/n.sh"
join = ["a", "b"]
inputs = { a = "a.score", b = "b.score" }
outputs = { action = "enum(accept, redo)", changes = "text" }
max_entries = 2
route = { on = "action", accept = "end", redo = "make" }

[states.end]
agent = { prompt = "p.md" }
inputs = { plan = "make.plan" }
outputs = { text = "text" }
"#;

const LIST: &str = r#"
[states.list]
kind = "command"
run = "sh nodes/n.sh"
entry = true
outputs = { items = "list[text]" }
next = "each"

[states.each]
agent = { prompt = "p.md" }
inputs = { item = "list.items" }
outputs = { score = "text", weight = "int" }
foreach = { over = "item", max = 3 }
next = "end"

[states.end]
agent = { prompt = "p.md" }
inputs = { scores = "each.score", weights = "each.weight" }
outputs = { text = "text" }
"#;

const ONE: &str = r#"
[states.one]
entry = true
agent = { prompt = "p.md" }
outputs = { text = "text" }
"#;

struct Scene {
    dir: PathBuf,
    machine: Machine,
    run: Run,
    r: Value,
    actions: Vec<Value>,
    now: u64,
}

impl Drop for Scene {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

impl Scene {
    fn new(run: &str, states: &str) -> Self {
        static N: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "prime-flow-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let flow = dir.join("test");
        fs::create_dir_all(flow.join("nodes")).unwrap();
        fs::write(flow.join("p.md"), "Do it.").unwrap();
        fs::write(flow.join("nodes/n.sh"), "printf '{}'\n").unwrap();
        fs::write(
            flow.join("machine.toml"),
            format!("format = 1\nname = \"test\"\nversion = 1\ndescription = \"t\"\n[run]\n{run}\n{states}"),
        )
        .unwrap();
        let machine = prime_format::load_machine_dir(&flow)
            .unwrap_or_else(|p| panic!("{}", crate::library::join(&p)));
        let (run, r) = Run::start(&machine, &dir, Map::new(), &dir, 0);
        let mut scene = Self {
            dir,
            machine,
            run,
            r: Value::Null,
            actions: Vec::new(),
            now: 0,
        };
        scene.absorb(r);
        scene
    }

    /// The mod's part: every requested agent starts at once, and its id is `ag-<key>`.
    fn absorb(&mut self, r: Value) {
        let fresh = r["actions"].as_array().unwrap().clone();
        self.r = r;
        self.actions = fresh.clone();
        for action in fresh.iter().filter(|a| a["type"] == "agent") {
            let key = action["key"].as_str().unwrap().to_string();
            let r = self.send(Event::Started {
                agent: format!("ag-{key}"),
                key,
            });
            assert_eq!(r["actions"], json!([]));
            self.r["deadline"] = r["deadline"].clone();
        }
    }

    fn send(&mut self, event: Event) -> Value {
        // Every event goes through the file, as in the program.
        self.run = serde_json::from_str(&serde_json::to_string(&self.run).unwrap()).unwrap();
        self.run.receive(&self.machine, &self.dir, event, self.now)
    }

    fn event(&mut self, event: Event) {
        let r = self.send(event);
        self.absorb(r);
    }

    fn keys(&self) -> Vec<&str> {
        self.actions
            .iter()
            .filter_map(|a| a["key"].as_str())
            .collect()
    }

    fn deliver(&mut self, key: &str, values: Value) -> Option<String> {
        let Value::Object(values) = values else {
            panic!("object")
        };
        let r = self.send(Event::Deliver {
            agent: format!("ag-{key}"),
            values,
        });
        r["rejection"].as_str().map(str::to_string)
    }

    fn agent(&mut self, key: &str, values: Value) {
        assert_eq!(self.deliver(key, values), None);
        self.end(key, "");
    }

    fn end(&mut self, key: &str, error: &str) {
        self.event(Event::AgentEnded {
            agent: format!("ag-{key}"),
            error: error.into(),
        });
    }

    fn command(&mut self, key: &str, values: Value) {
        self.event(Event::Outcome {
            key: key.into(),
            values: Some(values),
            error: String::new(),
            timed_out: false,
        });
    }

    fn status(&self) -> &str {
        self.r["view"]["status"].as_str().unwrap()
    }
}

#[test]
fn a_loop_redoes_the_work_with_the_changes_and_the_join_waits_for_both() {
    let mut c = Scene::new("", LOOP);
    assert_eq!(c.keys(), ["0.0.1"]);
    assert_eq!(c.actions[0]["model"], "haiku");
    assert!(
        c.actions[0]["prompt"]
            .as_str()
            .unwrap()
            .contains("(no value)")
    );
    c.agent("0.0.1", json!({ "plan": "v1" }));
    assert_eq!(c.keys(), ["1.0.1", "2.0.1"]);
    c.agent("1.0.1", json!({ "score": 3 }));
    assert!(c.keys().is_empty());
    c.agent("2.0.1", json!({ "score": 4 }));
    assert_eq!(c.actions[0]["inputs"], json!({ "a": 3, "b": 4 }));
    c.command("3.0.1", json!({ "action": "redo", "changes": "shorten" }));
    assert!(c.actions[0]["prompt"].as_str().unwrap().contains("shorten"));
    c.agent("4.0.1", json!({ "plan": "v2" }));
    c.agent("5.0.1", json!({ "score": 9 }));
    assert!(
        c.keys().is_empty(),
        "b of the second round is still running"
    );
    c.agent("6.0.1", json!({ "score": 8 }));
    assert_eq!(c.actions[0]["inputs"], json!({ "a": 9, "b": 8 }));
    c.command("7.0.1", json!({ "action": "accept", "changes": "" }));
    assert!(c.actions[0]["prompt"].as_str().unwrap().contains("v2"));
    c.agent("8.0.1", json!({ "text": "finished" }));
    assert_eq!(c.status(), "completed");
    let notice = c.r["notice"].as_str().unwrap();
    assert!(notice.contains("completed") && notice.contains("finished"));
}

#[test]
fn a_blocked_loop_shows_in_the_notice() {
    let mut c = Scene::new(
        "",
        &LOOP.replace(
            "changes = \"judge.changes?\" }\noutputs = { plan = \"text\" }\nmax_entries = 2",
            "changes = \"judge.changes?\" }\noutputs = { plan = \"text\" }\nmax_entries = 1",
        ),
    );
    c.agent("0.0.1", json!({ "plan": "v1" }));
    c.agent("1.0.1", json!({ "score": 3 }));
    c.agent("2.0.1", json!({ "score": 4 }));
    c.command("3.0.1", json!({ "action": "redo", "changes": "x" }));
    assert_eq!(c.status(), "completed");
    assert!(
        c.r["notice"]
            .as_str()
            .unwrap()
            .contains("make had already run 1")
    );
}

#[test]
fn one_agent_per_item_with_parallel_and_item_limits() {
    let mut c = Scene::new("max_parallel = 2", LIST);
    c.command("0.0.1", json!({ "items": ["x", "y", "z", "extra"] }));
    assert_eq!(c.keys(), ["1.0.1", "1.1.1"]);
    c.agent("1.1.1", json!({ "score": "B", "weight": 2 }));
    assert_eq!(c.keys(), ["1.2.1"]);
    c.agent("1.2.1", json!({ "score": "C", "weight": 3 }));
    c.agent("1.0.1", json!({ "score": "A", "weight": 1 }));
    let prompt = c.actions[0]["prompt"].as_str().unwrap();
    assert!(prompt.contains("A\n\nB\n\nC") && prompt.contains("[1,2,3]"));
    c.agent("2.0.1", json!({ "text": "done" }));
    let notice = c.r["notice"].as_str().unwrap();
    assert!(
        notice.contains("each: 1 of 4 items were left out, because max = 3"),
        "{notice}"
    );
}

#[test]
fn an_optional_output_may_stay_out() {
    let mut c = Scene::new(
        "",
        r#"
[states.one]
entry = true
agent = { prompt = "p.md" }
outputs = { text = "text", risk = { type = "text?", description = "What may break." } }
next = "two"

[states.two]
kind = "command"
run = "sh nodes/n.sh"
inputs = { risk = "one.risk?" }
outputs = { note = "text?" }
next = "three"

[states.three]
agent = { prompt = "p.md" }
inputs = { note = "two.note?" }
outputs = { link = "text?" }
"#,
    );
    let prompt = c.actions[0]["prompt"].as_str().unwrap();
    assert!(prompt.contains("- `risk`: text. What may break. (optional"));
    assert!(prompt.contains("Without the delivery the step fails"));
    c.agent("0.0.1", json!({ "text": "ok", "risk": null }));
    assert_eq!(c.actions[0]["inputs"], json!({ "risk": null }));
    c.command("1.0.1", json!({ "note": null }));
    let prompt = c.actions[0]["prompt"].as_str().unwrap();
    assert!(prompt.contains("### note\n\n(no value)"));
    assert!(!prompt.contains("Without the delivery"));
    c.end("2.0.1", "");
    assert_eq!(c.status(), "completed");
}

#[test]
fn what_the_model_reads_stays_in_english() {
    prime_format::language::choose("pt-BR");
    let mut c = Scene::new("", ONE);
    assert!(
        c.actions[0]["prompt"]
            .as_str()
            .unwrap()
            .contains("- `text`: text")
    );
    let refusal = c.deliver("0.0.1", json!({ "txet": "ok" })).unwrap();
    assert!(refusal.contains("not an output of this step"), "{refusal}");
    assert!(crate::text::summary(&c.machine).contains("Etapas:"));
    c.end("0.0.1", "");
    assert!(c.r["notice"].as_str().unwrap().contains("sem entregar"));
    prime_format::language::choose("en");
}

#[test]
fn an_empty_list_goes_straight_through() {
    let mut c = Scene::new("", LIST);
    c.command("0.0.1", json!({ "items": [] }));
    assert_eq!(c.keys(), ["2.0.1"]);
}

#[test]
fn a_wrong_delivery_names_the_field_and_a_partial_one_says_what_is_missing() {
    let mut c = Scene::new("", LIST);
    c.command("0.0.1", json!({ "items": ["x"] }));
    assert!(
        c.deliver("1.0.1", json!({ "weight": "many" }))
            .unwrap()
            .contains("weight")
    );
    assert!(c.deliver("1.0.1", json!({ "other": 1 })).is_some());
    assert!(
        c.deliver("1.0.1", json!({ "weight": 2 }))
            .unwrap()
            .contains("score")
    );
    assert_eq!(c.deliver("1.0.1", json!({ "score": "ok" })), None);
    assert!(c.deliver("outsider", json!({ "score": "ok" })).is_some());
}

#[test]
fn retries_and_ignores_the_result_of_the_old_attempt() {
    let mut c = Scene::new("", &format!("{ONE}retries = 1\n"));
    c.end("0.0.1", "");
    assert_eq!(c.keys(), ["0.0.2"]);
    assert!(c.deliver("0.0.1", json!({ "text": "stale" })).is_some());
    c.agent("0.0.2", json!({ "text": "recent" }));
    assert!(c.r["notice"].as_str().unwrap().contains("recent"));
}

#[test]
fn a_failure_pauses_and_resume_redoes_only_it() {
    let mut c = Scene::new("", LIST);
    c.command("0.0.1", json!({ "items": ["x", "y"] }));
    c.end("1.0.1", "crashed");
    assert_eq!(c.status(), "paused");
    assert!(c.r["notice"].as_str().unwrap().contains("crashed"));
    c.agent("1.1.1", json!({ "score": "B", "weight": 2 }));
    assert_eq!((c.status(), c.r["notice"].is_null()), ("paused", true));
    c.event(Event::Resume);
    assert_eq!(c.keys(), ["1.0.2"]);
    c.agent("1.0.2", json!({ "score": "A", "weight": 1 }));
    assert_eq!(c.keys(), ["2.0.1"]);
}

#[test]
fn continue_goes_on_without_the_failed_step() {
    let states = LIST
        .replace("each.score\"", "each.score?\"")
        .replace("each.weight\"", "each.weight?\"");
    let mut c = Scene::new("failure_policy = \"continue\"", &states);
    c.command("0.0.1", json!({ "items": ["x"] }));
    c.end("1.0.1", "crashed");
    assert!(
        c.actions[0]["prompt"]
            .as_str()
            .unwrap()
            .contains("(no value)")
    );
    c.agent("2.0.1", json!({ "text": "end" }));
    assert_eq!(c.status(), "failed");
    assert!(c.r["notice"].as_str().unwrap().contains("each: crashed"));

    // Without the required input, the next step fails too.
    let mut c = Scene::new("failure_policy = \"continue\"", LIST);
    c.command("0.0.1", json!({ "items": ["x"] }));
    c.end("1.0.1", "crashed");
    assert_eq!((c.status(), c.keys().len()), ("failed", 0));
}

#[test]
fn fail_fast_and_stop_cancel_what_is_running() {
    let mut c = Scene::new("failure_policy = \"fail_fast\"", LIST);
    c.command("0.0.1", json!({ "items": ["x", "y"] }));
    c.end("1.0.1", "crashed");
    assert_eq!(c.status(), "failed");
    assert_eq!(
        c.actions,
        [json!({ "type": "cancel", "agent": "ag-1.1.1" })]
    );
    c.end("1.1.1", "aborted");
    assert_eq!((c.status(), c.r["notice"].is_null()), ("failed", true));

    let mut c = Scene::new("", ONE);
    c.event(Event::Stop {
        reason: "you asked".into(),
    });
    assert_eq!((c.status(), c.r["notice"].is_null()), ("stopped", true));
    assert_eq!(c.actions.len(), 1);
    // An agent born after the stop is cancelled too.
    let r = c.send(Event::Started {
        key: "0.0.1".into(),
        agent: "late".into(),
    });
    assert_eq!(r["actions"][0]["agent"], "late");
}

#[test]
fn an_interrupted_flow_resumes_only_what_was_missing() {
    let mut c = Scene::new("max_parallel = 2", LIST);
    c.command("0.0.1", json!({ "items": ["x", "y", "z"] }));
    c.agent("1.0.1", json!({ "score": "A", "weight": 1 }));
    // Part of a delivery does not survive: the next subagent delivers everything.
    c.deliver("1.1.1", json!({ "score": "old" }));
    let interrupt = |reason: &str| Event::Interrupt {
        reason: reason.into(),
    };
    c.event(interrupt("the session ended"));
    assert_eq!((c.status(), c.r["notice"].is_null()), ("paused", true));
    assert_eq!(c.r["deadline"], Value::Null);
    assert_eq!(
        c.actions,
        [
            json!({ "type": "cancel", "agent": "ag-1.1.1" }),
            json!({ "type": "cancel", "agent": "ag-1.2.1" })
        ]
    );
    assert_eq!(
        c.r["view"]["steps"][1],
        json!({ "id": "each", "progress": "queued", "times": 1, "done": 1, "items": 3 })
    );
    // The session that opens says it again: the first reason stays and nothing starts.
    c.event(interrupt("the session restarted"));
    assert_eq!(c.r["view"]["reason"], "the session ended");
    assert_eq!(c.actions, [] as [Value; 0]);

    // What the old subagents still say does not count.
    assert!(c.deliver("1.1.1", json!({ "score": "late" })).is_some());
    c.end("1.2.1", "aborted");
    c.event(Event::Resume);
    assert_eq!(c.keys(), ["1.1.2", "1.2.2"]);
    assert_eq!(
        c.deliver("1.1.2", json!({ "weight": 2 })),
        Some("Saved. Still to deliver: score.".into())
    );
    c.agent("1.1.2", json!({ "score": "B" }));
    c.agent("1.2.2", json!({ "score": "C", "weight": 3 }));
    assert!(
        c.actions[0]["prompt"]
            .as_str()
            .unwrap()
            .contains("A\n\nB\n\nC")
    );
    c.agent("2.0.1", json!({ "text": "end" }));
    assert_eq!(c.status(), "completed");
    c.event(interrupt("the session ended"));
    assert_eq!(c.status(), "completed");
    assert!(c.r["rejection"].is_string());
}

#[test]
fn an_interrupted_command_step_runs_again_and_a_failure_keeps_its_reason() {
    let mut c = Scene::new("", LIST);
    c.event(Event::Interrupt {
        reason: "the session ended".into(),
    });
    assert_eq!(c.r["view"]["steps"][0]["progress"], "queued");
    c.command("0.0.1", json!({ "items": ["late"] }));
    assert_eq!((c.status(), c.keys().len()), ("paused", 0));
    c.event(Event::Resume);
    assert_eq!(c.keys(), ["0.0.2"]);
    c.command("0.0.2", json!({ "items": ["x", "y"] }));
    c.end("1.0.1", "crashed");
    c.event(Event::Interrupt {
        reason: "the session ended".into(),
    });
    assert_eq!(c.r["view"]["reason"], "each: crashed");
    c.event(Event::Resume);
    assert_eq!(c.keys(), ["1.0.2", "1.1.2"]);
}

#[test]
fn limits_pause_and_resume_grants_another_quota() {
    let mut c = Scene::new("max_children = 1", LIST);
    c.command("0.0.1", json!({ "items": ["x", "y"] }));
    assert_eq!((c.status(), c.keys().len()), ("paused", 1));
    c.agent("1.0.1", json!({ "score": "A", "weight": 1 }));
    c.event(Event::Resume);
    assert_eq!(c.keys(), ["1.1.1"]);

    let mut c = Scene::new("budget = \"10s\"", ONE);
    assert_eq!(c.r["deadline"], 10_000);
    c.now = 10_000;
    c.event(Event::Timeout);
    assert_eq!(c.status(), "paused");

    let mut c = Scene::new("", &format!("{ONE}budget = \"5s\"\nretries = 3\n"));
    c.now = 5000;
    c.event(Event::Timeout);
    assert_eq!((c.status(), c.keys().len()), ("paused", 0));
    assert_eq!(c.actions[0]["type"], "cancel");
}

#[test]
fn the_delivered_file_is_copied() {
    let mut c = Scene::new("", &ONE.replace("\"text\"", "\"file\""));
    assert!(c.deliver("0.0.1", json!({ "text": "missing" })).is_some());
    let original = c.dir.join("report.txt");
    fs::write(&original, "content").unwrap();
    c.agent("0.0.1", json!({ "text": "report.txt" }));
    fs::remove_file(&original).unwrap();
    let kept = c.run.steps["one"].values.as_ref().unwrap()["text"]
        .as_str()
        .unwrap();
    assert_eq!(fs::read_to_string(kept).unwrap(), "content");
}

#[test]
fn reads_the_typed_parameters() {
    let c = Scene::new(
        "",
        &format!(
            "[params]\ntask = {{ type = \"text\" }}\nmax = {{ type = \"int\", default = 3 }}\n{ONE}"
        ),
    );
    let read = |t| crate::library::read_params(&c.machine, t);
    assert_eq!(
        json!(read("fix a=b").unwrap()),
        json!({ "task": "fix a=b", "max": 3 })
    );
    assert_eq!(
        json!(read("max=5 task=two words").unwrap()),
        json!({ "task": "two words", "max": 5 })
    );
    for wrong in [
        "",
        "max=5",
        "task=x max=many",
        "extra task=x",
        "task=x task=y",
    ] {
        assert!(read(wrong).is_err(), "{wrong}");
    }
}
