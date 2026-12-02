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
| [`hooks/views.tsx`](../hooks/views.tsx) | What it draws: the panel, the cards and the approval of a flow |
| [`hooks/rules.ts`](../hooks/rules.ts) | Limits, what the commands read and the rules of what is drawn |
| [`hooks/languages/`](../hooks/languages) | Every text of the mod, one file per language, and how it finds the language of the person |
| [`types/index.d.ts`](../types/index.d.ts) | The state kept in the session |
| [`scripts/kernel.py`](../scripts/kernel.py) | The persistent Python: one process per session and per subagent, which ends together with Claude Code |
| [`scripts/repl.py`](../scripts/repl.py) | Opens, uses and closes that Python |
| [`scripts/gate.py`](../scripts/gate.py) | Runs a gate, and skips it if it passed and the files have not changed |
| [`scripts/flow.py`](../scripts/flow.py) | Builds the program on first use and passes the requests on |
| [`scripts/step.py`](../scripts/step.py) | Runs a Python step in its own process, with a time limit |
| [`scripts/messages.py`](../scripts/messages.py) | What the scripts say to the user, in each language |
| [`src/`](../src) | The flow runner, on top of `pa-factory` |
| [`src/approval.rs`](../src/approval.rs) | Keeps a copy of each approved flow of a project and compares it before a run |
| [`src/language.rs`](../src/language.rs) | `say!`, which picks the text in the language of the request |
| [`flows/`](../flows) | The flows that come with the mod |

The model gets four tools: `mcp__prime__python`, `mcp__prime__objective` (view and complete the objective), `mcp__prime__language` (change the language of the mod, when the user asks) and `mcp__prime__deliver`, which only works for the subagent of a flow.

A command started with `bash()` in the persistent Python runs in the background. If it ends without the model seeing the result, a notice arrives when the conversation is idle. Subagents do not get that notice, and `bash("command", notify=False)` turns it off, for a server for example.

## Drawing

`hooks/views.tsx` only uses the elements that the terminal, the desktop app, VS Code and mobile all have, so each one paints them its own way. Only the ◆ has a color of its own.

A card in the conversation is a copy of how things were: it goes to `cards` in the state, and the hook on `Placed` draws it by its id. A failure to place one never stops the work.

The approval of a flow takes the place of the output of `/flow run`. The text of that output stays, for where the card is not drawn.

## Languages

What the user reads is in the language of the user. What only the model reads stays in English: the instructions, the descriptions of the tools, the prompts of the flows and the refusals of a delivery.

The mod sends `language` in each request to `gate.py`, `flow.py` and `step.py`. Without it, or with one they do not know, they answer in English.

To add a language:

1. Copy `hooks/languages/en.ts`, translate it and list it in `hooks/languages/index.ts`, with the pattern that recognizes its name. The type `Messages` points out what is missing.
2. Add it to each text of `scripts/messages.py`.
3. Add it to `src/language.rs`, as one more argument of `say!`. The compiler points out each text that is missing.
4. Add it to the tests and to the README.

The refusal of a flow has a rule: in every language, the folder ends a line and the text ends with `/flow approve <name>`. That is how the mod finds the row where it draws the approval.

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

```bash
claude plugin validate .
```

The project does not use GitHub Actions: run all of this on your machine before opening a pull request, with `cargo fmt --check` and `cargo clippy --all-targets --locked -- -D warnings`.

`claude plugin test` does not start real subagents and does not draw on a real screen. After changing the flows, run one in a real session. After changing what the mod draws, look at it in the terminal and in the app.

## Publishing a version

1. Raise the `version` in `.claude-plugin/plugin.json` and in `Cargo.toml`.
2. Push to `main`.
3. Update the installed mod with the commands in the [README](../README.md#update-and-remove).

The Rust program is rebuilt by itself when `Cargo.toml`, `Cargo.lock` or `src/` change.
