# Inside the mod

The mod has three parts:

```text
Claude Code
  └─ hooks/register.tsx      commands, tools, panel and subagents
       ├─ scripts/prime      finds, downloads or builds the program, and runs it
       │    └─ src/*.rs      the program `prime`: gates, metrics, command steps and the flows
       └─ scripts/repl.py    the persistent Python, only when the computer has python3
            └─ scripts/kernel.py
```

The program calls no model and does not stay running: each command receives one JSON on stdin, does its work and answers one JSON on stdout. For a flow, it updates the state file and answers what to do; the mod is what starts the subagents.

| Command | What it does |
| --- | --- |
| `prime gate` | Runs a gate, and skips it if it passed and the files have not changed |
| `prime metrics` | Keeps the local metrics, if the person turned them on, and sums them up |
| `prime flow` | Lists, checks, approves and runs the flows, and finds the flow of a session that was opened again |
| `prime step` | Runs a command step of a flow in its own group of processes, with a time limit |
| `prime split-changes` | The first step of `review-changes`: splits the changed files in parts |

Python is only in the persistent REPL, where it saves tokens: the model keeps large data in variables and puts only the conclusion in the conversation. The rest of the mod does not need it, and `scripts/prime --has-python` says, once per session, whether the tool and its instructions appear.

| File | What it does |
| --- | --- |
| [`hooks/register.tsx`](../hooks/register.tsx) | The mod |
| [`hooks/views.tsx`](../hooks/views.tsx) | What it draws: the panel, the cards and the approval of a flow |
| [`hooks/rules.ts`](../hooks/rules.ts) | Limits, what the commands read and the rules of what is drawn |
| [`hooks/languages/`](../hooks/languages) | Every text of the mod, one file per language, and how it finds the language of the person |
| [`types/index.d.ts`](../types/index.d.ts) | The state kept in the session |
| [`scripts/prime`](../scripts/prime) | Runs a command of the program. The first time, it downloads the program published for exactly this code, or builds it with Rust. `--if-ready` uses only a program already there, and `--code` prints the digest of the code |
| [`scripts/kernel.py`](../scripts/kernel.py) | The persistent Python: one process per session and per subagent, which ends together with Claude Code |
| [`scripts/repl.py`](../scripts/repl.py) | Opens, uses and closes that Python |
| [`scripts/build-programs`](../scripts/build-programs) | Builds the program for each system and writes `programs.json` |
| [`programs.json`](../programs.json) | The release that has the programs, the code they came from and the SHA-256 of each one |
| [`src/`](../src) | The program `prime`: one module per command, and the flow runner on top of `prime-format` |
| [`crates/prime-format`](../crates/prime-format) | The format of a flow: reads the folder and checks every rule before anything runs |
| [`src/approval.rs`](../src/approval.rs) | Keeps a copy of each approved flow of a project and compares it before a run |
| [`crates/prime-format/src/language.rs`](../crates/prime-format/src/language.rs) | `say!`, which picks the text in the language of the request |
| [`flows/`](../flows) | The flows that come with the mod |
| [`.rpw.toml`](../.rpw.toml) | The checks of each pull request |

## A session that opens again

The state of Claude Code (`$.state`) lives as long as its process, and is empty in another session. When a session opens again it is another process, so what has to come back is kept outside, under the id of the session:

- **The flow:** each run keeps the id in the file `session` next to `state.json`, and `prime flow` looks for it. It does so with `--if-ready`: most sessions never use a flow, and with no program there is no run to find.
- **The objective and the gates:** in `$.store`, in the key `session:<id>`. `savedSession` and `openedSession`, in `hooks/rules.ts`, say what goes in and what is accepted back.

How the objective and the gates are kept:

- They are saved at every change, because a process that is killed has no last moment. Change them only with `changeObjective` and `changeGates`, which save.
- A gate loses its result in the copy before it runs, and gets the new one after. The digest of the files, the output and the failures are not saved: the gate runs again, and its output may have a secret.
- Autonomous mode is not in the copy, so no copy can turn it on.
- They are looked for once per session: at the start, in the first command or in the first message. A conversation picked in `/resume` has no `session.start`.
- With no objective and no gate, the key goes away. If a save fails, the mod tries to take the old copy away and tells the person.
- What is read is checked field by field, since it may be damaged or from another version. Change `format` when an older version would read the new copy wrongly.

Why in `$.store`: it is a file of the mod in the folder of Claude Code, outside the project, that only the user can read, and Claude Code locks it at each write. A gate is a shell command, so whoever writes there chooses a command that may run. Only the commands that come from the user change it, and no tool of the mod writes in those keys. A model with permission to write in that folder could already change the mod itself, which is in the same folder, so the copy gives it nothing new. `$.state` with `lasts: 'transcript'` does not serve: it needs a newer Claude Code, comes back in a fork, and a rewind would bring back what the person removed.

## The limit of tokens

The hook on `turn.step` runs before each request to the model, of the conversation and of every subagent. That is where `mayAskModel` asks for the limit, the first time after the person sends something, and asks again when it is reached. If they choose to stop, the hook answers in place of the model and no request is sent.

The first question holds the work for at most `ANSWER_WAIT`, and is not asked in autonomous mode, since there may be nobody to answer. `$.ui.ask` cannot be cancelled: the question stays open, and `chooseLimit` still takes a late answer. The question of a limit that was reached has no such time: the person chose that limit, and going on would break it.

The limit and what was used are in `budget`, in the state of the session, and in `$.store`, in the key `tokens:<session>`, saved at the end of each turn. They are apart from the objective and the gates because almost every session has a limit, and the mod only keeps the last 100 of each.

## The metrics

They are off until the person sends `/prime metrics on`, which only they can do. The choice is in `$.store`, in the key `metrics`, and `record` reads it at each event, so turning them off counts in every open session.

`record` hands a `Metric` to `prime metrics`, which adds a line to `metrics.jsonl` in the data folder of the mod. It holds nothing up, and a failure never stops the work. A process that is killed loses what was still being written.

These rules keep them private. Do not loosen them:

- A field is a number, a yes or no, or a word of a closed list. No field takes free text, not even cut or as a digest: a digest of a short command can be guessed.
- `prime metrics` refuses a line with any other field, when it writes and when it reads. The list is there, in `src/metrics.rs`, and in the type `Metric`.
- The id of the session goes in as a short digest, only to group its events. It can be matched with the conversations on the same computer.
- The model only goes in when it has a common Claude name; any other is `other`, because the name may have an account in it.
- Nothing of this uses the network.

To measure something new, add it to `Metric`, to `EVENTS` and to the list in the README.

## Tools

The model gets four tools: `mcp__prime__python` (only with a `python3` on the computer), `mcp__prime__objective` (view and complete the objective), `mcp__prime__language` (change the language of the mod, when the user asks) and `mcp__prime__deliver`, which only works for the subagent of a flow.

A command started with `bash()` in the persistent Python runs in the background. If it ends without the model seeing the result, a notice arrives when the conversation is idle. Subagents do not get that notice, and `bash("command", notify=False)` turns it off, for a server for example.

## Drawing

`hooks/views.tsx` only uses the elements that the terminal, the desktop app, VS Code and mobile all have, so each one paints them its own way. Only the ◆ has a color of its own.

A card in the conversation is a copy of how things were: it goes to `cards` in the state, and the hook on `Placed` draws it by its id. A failure to place one never stops the work.

What Prime did is in `log`, in the state of the session: the last 50 activities, which the line above the prompt and the panel read. `note` writes one and `settle` says how it ended. Like the cards, it is only for the eyes: it costs no tokens, and a failure to write it never stops the work. The title of a Python cell is the exception: Claude writes it in the call, and without one the mod uses the first comment or line of the code.

The approval of a flow takes the place of the output of `/flow run`. The text of that output stays, for where the card is not drawn.

## Languages

What the user reads is in the language of the user. What only the model reads stays in English: the instructions, the descriptions of the tools, the prompts of the flows and the refusals of a delivery.

The mod sends `language` in each request to the program, and `PRIME_LANGUAGE` to `scripts/prime`. Without it, or with one they do not know, they answer in English.

To add a language:

1. Copy `hooks/languages/en.ts`, translate it and list it in `hooks/languages/index.ts`, with the pattern that recognizes its name. The type `Messages` points out what is missing.
2. Add it to each text of `scripts/prime`.
3. Add it to `crates/prime-format/src/language.rs`, as one more argument of `say!`. The compiler points out each text that is missing.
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
cargo fmt --all --check
```

```bash
cargo clippy --workspace --all-targets --locked -- -D warnings
```

```bash
cargo test --workspace --locked
```

```bash
shellcheck scripts/prime scripts/build-programs
```

```bash
python3 tests/test_repl.py
```

```bash
claude plugin test .
```

```bash
claude plugin validate .
```

Run all of this before opening a pull request. The project does not use GitHub Actions: [Raven Pennyworth](https://github.com/alexkads/RavenRS/tree/main/tools/raven-pennyworth) runs the same checks, from `.rpw.toml`, on a machine of the maintainer, and puts the result in the pull request. It does not run pull requests that come from a fork: the maintainer runs those by hand, after reading them.

`claude plugin test` does not start real subagents. After changing the flows, the mod or the way they talk, run the flows in a real session:

```bash
cargo run --example real_session
```

It opens Claude Code with the code of this folder and checks a whole flow, `/flow stop`, a failure with `/flow resume`, and a session that closes halfway and opens again, with its objective, its gates and its flow. It takes about three minutes, needs `claude` logged in and **spends tokens of your account** (Haiku, few). That is why it only runs when someone asks. For one case, say its name: `cargo run --example real_session -- reopen`.

No test draws on a real screen. After changing what the mod draws, look at it in the terminal and in the app.

## Publishing a version

1. Raise the `version` in `.claude-plugin/plugin.json` and in `Cargo.toml`, and run `cargo check` to update `Cargo.lock`.
2. If any file of Rust, `Cargo.toml` or `Cargo.lock` changed since the last version, the new version included, build the programs on a Mac and commit `programs.json`:

   ```bash
   scripts/build-programs v<version> <folder for the programs>
   ```

3. Merge into `main`.
4. Publish the programs right away: `gh release create v<version> <folder>/prime-*`.
5. Update the installed mod with the commands in the [README](../README.md#update-and-remove), and run `/flow`, which gets the new program.

The mod only downloads a program built from exactly its own code. With other code, or without the release, it builds the program with Rust.
