# Inside the mod

The mod has three parts:

```text
Claude Code
  └─ hooks/register.tsx      commands, tools, panel and subagents
       ├─ scripts/*.py       persistent Python, gates and Python steps
       └─ scripts/flow.py
            └─ src/*.rs      decides the next step of a flow and checks the outputs
```

The Rust program calls no model and does not stay running: it receives an event as JSON, updates the state file and answers what to do. The mod is what starts the subagents.

| File | What it does |
| --- | --- |
| [`hooks/register.tsx`](../hooks/register.tsx) | The mod |
| [`hooks/rules.ts`](../hooks/rules.ts) | Limits and the texts sent to the model |
| [`types/index.d.ts`](../types/index.d.ts) | The state kept in the session |
| [`scripts/kernel.py`](../scripts/kernel.py) | The persistent Python: one process per session and per subagent, which ends together with Claude Code |
| [`scripts/repl.py`](../scripts/repl.py) | Opens, uses and closes that Python |
| [`scripts/gate.py`](../scripts/gate.py) | Runs a gate, and skips it if the files have not changed |
| [`scripts/flow.py`](../scripts/flow.py) | Builds the program on first use and passes the requests on |
| [`scripts/step.py`](../scripts/step.py) | Runs a Python step in its own process, with a time limit |
| [`src/`](../src) | The flow runner, on top of `pa-factory` |
| [`flows/`](../flows) | The flows that come with the mod |

The model gets three tools: `mcp__prime__python`, `mcp__prime__objective` (view and complete the objective) and `mcp__prime__deliver`, which only works for the subagent of a flow.

A command started with `bash()` in the persistent Python runs in the background. If it ends without the model seeing the result, a notice arrives when the conversation is idle. Subagents do not get that notice.

## Testing a change

To use the code of the folder without installing it:

```bash
claude --plugin-dir <folder of this repository>
```

Claude Code generates the types in `.claude-plugin/types/` when it loads the mod.

The tests, at the root of the repository:

```bash
cargo test
```

```bash
python3 tests/test_scripts.py
```

```bash
claude plugin test .
```

`claude plugin test` does not start real subagents. After changing the flows, run one in a real session.

## Publishing a version

1. Raise the `version` in `.claude-plugin/plugin.json`.
2. Push to `main`.
3. Update the installed mod with the commands in the [README](../README.md#update-and-remove).

The Rust program is rebuilt by itself when `Cargo.toml`, `Cargo.lock` or `src/` change.
