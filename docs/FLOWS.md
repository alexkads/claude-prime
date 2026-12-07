# How to create a flow

A flow is a folder with a `machine.toml` file that describes the steps. Each step is a Claude **subagent** or a **command** that runs on your computer. The outputs of one step become inputs of the next ones.

Use a flow when the same work repeats and has clear steps. For a one-off task, asking Claude directly is simpler.

## Where to put it

The mod looks in this order, and the first one with that name wins:

1. `.claude/flows/<name>/`, in the project;
2. `~/.claude/flows/<name>/`, for all your projects;
3. [`flows/`](../flows), which comes with the mod.

A flow from the project only runs after you approve it. See [Before running someone else's flow](#before-running-someone-elses-flow).

## A complete example

This flow summarizes each Markdown file in a folder and joins everything in a single text:

```text
.claude/flows/summarize-texts/
├── machine.toml
├── nodes/
│   └── files.sh
└── prompts/
    ├── join.md
    └── summarize.md
```

`machine.toml`:

```toml
format = 1
name = "summarize-texts"
version = 1
description = "Summarizes each Markdown file in a folder and joins the summaries"

[params]
folder = { type = "text", default = ".", description = "Folder with the files" }

[states.find]
entry = true
kind = "command"
run = 'bash "$PRIME_FLOW_DIR/nodes/files.sh"'
outputs = { files = "list[text]" }
next = "summarize"

[states.summarize]
agent = { prompt = "prompts/summarize.md", model = "haiku" }
inputs = { file = "find.files" }
outputs = { summary = "text" }
foreach = { over = "file", max = 5 }
retries = 1
next = "join"

[states.join]
agent = { prompt = "prompts/join.md", model = "haiku" }
inputs = { summaries = "summarize.summary" }
outputs = { text = "text" }
```

`nodes/files.sh`, which uses [jq](https://jqlang.org) to read and write JSON:

```bash
set -euo pipefail
folder=$(jq -r .folder)
files=$(find "$folder" -maxdepth 1 -name '*.md' | sort)
if [ -z "$files" ]; then
  echo "no .md file in the folder" >&2
  exit 1
fi
printf '%s\n' "$files" | jq -R . | jq -s '{files: .}'
```

`prompts/summarize.md`:

```markdown
Read the file `{{file}}` and summarize it in up to three sentences. Do not change anything.
```

`prompts/join.md`:

```markdown
Join these summaries in a short text, without repeating ideas:

{{summaries}}
```

Check it first, approve it, then run it:

```text
/flow check summarize-texts
/flow approve summarize-texts
/flow run summarize-texts folder=docs
```

What happens:

1. `find` runs the script, which returns the list of files.
2. `summarize` runs once for each item of the list, with the subagents in parallel. `max = 5` is the most it runs: with more files, the result says how many were left out.
3. `join` starts when all of them have finished and receives every summary.
4. The result of the last step arrives in the conversation.

## Command steps

A command step runs its `run` with `bash`, in the folder of the project:

- it gets the inputs and the parameters as one JSON object on stdin;
- it answers the outputs as one JSON object on stdout, one key per output;
- what it writes to stderr only shows when it fails;
- it fails when it exits with a code other than 0, when stdout is not a JSON object, or when its time runs out. Then the whole group of processes it started is stopped.

Two variables help: `PRIME_FLOW_DIR` is the folder of the flow, for the scripts that come with it, and `PRIME` is the program of the mod. Any language works, as long as it reads and writes JSON: `bash` with `jq`, `node`, a program of yours. A command step cannot have a `file` output: only what a subagent delivers is copied.

Flows written for an older version used `kind = "python"`. Those steps no longer exist: `/flow check` points them out, and each one becomes a command step.

## Parameters

Parameters live in `[params]` and are filled in on the command line, as `name=value`. A value goes up to the next `name=`, so it can have spaces. If only one parameter is required, you can write the value directly, without the name.

Every parameter can be used in the prompts, as `{{folder}}`, and reaches the command steps.

## Types

| Type | Value |
| --- | --- |
| `text` | Text |
| `int`, `float`, `bool` | Whole number, number, true or false |
| `file` | Path of a file. The mod keeps a copy of the file a subagent delivers |
| `json` | Any JSON value |
| `enum(accept, redo)` | One of the values in the list |
| `list[text]` | List of another type |
| `finding` | A record of yours, declared in `[types.finding]` |

A record:

```toml
[types.finding]
file = "text"
line = "int"
problem = "text"
```

A subagent delivers its outputs through the `deliver` tool. If a type is wrong, the delivery is refused with the reason, and the subagent fixes it right away.

An output or a field of a record is required, unless its type ends with `?`. To tell the subagent what to put there, write the type with a description:

```toml
outputs = { text = "text", risk = { type = "text?", description = "What may break, if anything." } }
```

The subagent may leave `risk` out. A command may too, or answer `null` in it. The step that reads it writes `risk = "write.risk?"`, and gets `(no value)` in the prompt, or `null` in the JSON of a command. An optional output cannot choose a `route`.

## What a step can have

| Field | What it is for |
| --- | --- |
| `entry = true` | It is the first step |
| `agent` | Subagent step: `prompt` and, if you want, `model`, `rubric`, `role` and `name`, which is what the list of subagents shows |
| `kind = "command"` and `run` | Command step: a line that `bash` runs. See [Command steps](#command-steps) |
| `inputs` | Where each input comes from: `step.output`. With `?` at the end, the input may have no value |
| `outputs` | The outputs, their types and, if you want, a description of each one |
| `next` | The next step, or a list of steps that start together |
| `join` | Waits for every step in the list before starting. They must all run in the same pass |
| `route` | Chooses the next step by the value of an `enum` output |
| `foreach` | Runs once per item of a list, up to `max` items. The next step gets every output together: texts in one text, the rest in a list |
| `retries` | How many times to try again after a failure |
| `budget` | Maximum time for the step, such as `"10m"` |
| `max_entries` | How many times the step can run. Required in every step of a loop |
| `failure_policy` | What to do when the step fails for good |

`model` accepts `haiku`, `sonnet`, `opus`, `fable` or a `claude-*` id. Without it, the default subagent model applies.

When several steps use the same model, give it a name in `[roles]` and use `role = "judge"` in each `agent`:

```toml
[roles]
judge = { model = "opus" }
```

`failure_policy` accepts:

- `escalate` (default): pauses the flow and waits for you to use `/flow resume`;
- `fail_fast`: ends the flow;
- `continue`: goes on without the outputs of that step.

## Repeating until it is good

With `route`, a step can send the work back. Here one subagent writes and another judges, three times at most:

```toml
format = 1
name = "write-and-judge"
version = 1
description = "Writes a text and redoes it until the judge accepts"

[params]
topic = { type = "text" }

[states.write]
entry = true
agent = { prompt = "prompts/write.md", model = "haiku" }
inputs = { changes = "judge.changes?" }
outputs = { text = "text" }
max_entries = 3
next = "judge"

[states.judge]
agent = { prompt = "prompts/judge.md", model = "haiku" }
inputs = { text = "write.text" }
outputs = { decision = "enum(accept, redo)", changes = "text" }
max_entries = 3
route = { on = "decision", accept = "publish", redo = "write" }

[states.publish]
kind = "command"
run = 'jq "{final: .text}"'
inputs = { text = "write.text" }
outputs = { final = "text" }
```

## Rubric

A rubric gives a subagent the rules to judge by. Point to the file in `agent`, with `rubric = "rubrics/review.toml"`:

```toml
[[rule]]
id = "correctness"
check = "Is there a concrete case in which the new code gives a wrong result?"
default = "blocker"
```

`default` is the severity: `blocker`, `major`, `minor` or `nit`. There is an example in use in [`review-changes`](../flows/review-changes).

## Limits

The limits of the whole flow live in `[run]`:

| Field | What it limits | Default |
| --- | --- | --- |
| `max_parallel` | Steps at the same time | 8 |
| `max_children` | Subagents per run | 50 |
| `budget` | Total time | no limit |
| `failure_policy` | Policy of the steps that do not state their own | `escalate` |

A flow has 100 steps at most. A command step has 60 seconds by default and 9 minutes at most. When a limit of the flow runs out, the flow pauses, and `/flow resume` gives it another quota.

## When the session closes

The flow pauses, and nothing runs by itself when you open the session again. `/flow resume` then continues: the steps and items that had finished keep their outputs, and the ones that were running start over, without counting as a failure. A step that changes files can therefore find what its first attempt left.

`/flow stop` and the Stop button are final: a stopped flow does not continue.

## When the flow has a mistake

`/flow check` and `/flow run` read the whole folder before anything runs. They show every problem at once, each with its file, its line and, when there is one, the name you probably meant:

```text
machine.toml:12: run.max_paralel: unknown field (did you mean "max_parallel"?)
machine.toml:58: states.ship.inputs.plan: there is no step "desing" (did you mean "design"?); the flow has: design, review, ship
prompts/ship.md:3: states.ship: {{plann}} is not a parameter nor an input of this step (did you mean "plan"?); it has: plan, task
```

Once `machine.toml` has no such problem, they follow the paths of the flow and refuse one that could not end well:

- a step that nothing leads to;
- a step in a loop without `max_entries`;
- a `join` of steps that never run in the same pass, such as two choices of one `route`;
- an input without `?` that comes from a step some path skips.

## What does not work here

The format began as the one of `pa-factory`, from [Prime Agent](https://github.com/PrimeIntellect-ai/prime-agent), and has its own path since then. A flow written for Prime Agent may need changes: there is no `resident`, no `thinking`, no `MACHINE.md` and no model other than Claude.

`/flow check` says what to change.

## Before running someone else's flow

Command steps run without asking for permission, with the same access you have on the computer. Read the `run` of each step, and the scripts it calls, first.

That is why a flow in `.claude/flows` of the project asks for your approval. `/flow run` then shows the steps, the files and what changed in each one since the last approval. The button approves exactly the files shown, even if the folder has changed in the meantime: in that case, it asks again.

There is no button when a file cannot be shown whole: a binary, one with invisible or control characters, or more than 60,000 characters in all. Read the folder and use `/flow approve <name>`, which also works before the first run.

The mod keeps a copy of what you approved and compares every file before each run. If one changed, even in a comment, nothing runs until you approve again. Flows in `~/.claude/flows` and the ones that come with the mod do not ask.

The approval covers the folder of the flow. A command can still call other files of the project or programs of the computer, and those are not compared.
