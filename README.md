# prime

**prime** is a mod for [Claude Code](https://claude.com/claude-code). It helps Claude carry out long work: you say what you want, choose the commands that prove it is done, and Claude works until then or until a limit.

It is inspired by [Prime Agent](https://github.com/PrimeIntellect-ai/prime-agent), from Prime Intellect. It is an independent project, not affiliated with Prime Intellect or Anthropic. You keep using the normal Claude Code, with your account and your permissions.

## What it does

| Without the mod | With the mod |
| --- | --- |
| Claude says "done", and later you find out something was missing | An **objective** only closes with proof for each requirement |
| You run the tests and paste the error into the conversation | **Gates** run by themselves, and the error goes back to Claude to fix |
| Every time it stops, you type "continue" | **Autonomous mode** goes on by itself, with limits on time, turns and tokens |
| A huge log fills the conversation | The **persistent Python** keeps the log in a variable and shows only the conclusion |
| You coordinate several subagents by hand | A **flow** runs the subagents in steps and checks what each one delivers |
| You repeat the same correction in another conversation | **Refine** proposes saving what the conversation taught |

## Install

You need:

- Claude Code with support for mods (tested on versions 2.1.330 and 2.1.332);
- macOS or Linux. The mod was tested on macOS; **it does not work on Windows**;
- Python 3.9 or newer, as the `python3` command;
- [Rust](https://rustup.rs), only if you are going to use flows.

In the terminal:

```bash
claude plugin install prime --marketplace alexkads/claude-prime
```

Open a new session and type `/prime`. If the panel opens, it is working.

## First use

Suppose a project whose tests are broken. Inside Claude Code, type one line at a time:

```text
/objective the cart tests pass and the total includes shipping
/gate npm test
/autonomous
```

1. `/objective` says what being done means.
2. `/gate` says which command checks it. Use the one your project has: `cargo test`, `pytest`, `npm run lint`. There can be more than one, and they run in order.
3. `/autonomous` starts. The gates run at the end of each turn. If one fails, Claude receives the error and continues.

The work stops when the objective closes, when a limit runs out or when you say so, with `/autonomous stop` or the Stop button. `/prime` shows the progress.

For a quick task, without an objective:

```text
/gate npm run lint
/autonomous --minutes 10 fix the lint errors
```

## Commands

| Command | What it does |
| --- | --- |
| `/objective <text>` | Sets the objective. Also `/objective pause`, `/objective resume` and `/objective clear`. |
| `/gate <command>` | Adds a command that says whether the work is done. Also `/gate clear`. |
| `/autonomous [options] [task]` | Works without asking. Also `/autonomous stop`. |
| `/flow` | Lists the flows and shows the one that is running. |
| `/flow run <name> [parameter=value]` | Starts a flow. |
| `/flow check <name>` | Shows the steps and points out errors, without running anything. |
| `/flow stop` and `/flow resume` | Stops for good, or continues a paused flow. |
| `/refine [focus]` | Looks in the conversation for what is worth saving and proposes a small change. |
| `/prime` | Opens the panel. `/prime reset` clears the Python variables. |

You are the one who decides: Claude cannot create an objective or a gate, turn on autonomous mode or start a flow on its own.

The objective command is not called `/goal` because Claude Code already has a command with that name.

## Each part in more detail

### Objective

The objective belongs to the session. To close it, Claude has to list each requirement with its proof, and the gates run first. If a gate fails, the objective stays open.

Claude Code asks for your permission the first time Claude uses the `mcp__prime__objective` tool. Before you leave autonomous mode working alone, allow that tool, or the work waits for your answer.

Claude itself writes the proof, and the mod cannot tell whether it is good. The real check is the gate, so create one whenever you can.

### Gates

A gate passes when the command exits with code 0. In a Git project, a gate that failed does not run again until some file changes.

### Autonomous mode

| Limit | Default | How to change it |
| --- | --- | --- |
| Times the mod tells Claude to continue | 3 | `--rounds 5` |
| Model responses | 12 | `--turns 30` |
| Time | 30 minutes | `--minutes 60` |
| Tokens (input, output and cache writes) | 80,000 | `--tokens 200000` |
| Retries per gate | 3 | fixed |
| Time for each gate | 5 minutes | fixed |

The limits are checked between turns. A turn that has begun runs to its end, so usage can go a little over the limit.

Claude Code permissions still apply. If Claude needs your authorization for something, the request appears as usual.

### Persistent Python

Claude gets a Python where variables and functions stay between calls. It uses it to cross many files or read a large log. You do not have to do anything. The code goes through the normal Claude Code permission.

### Flows

A flow splits a job into steps. Each step is a subagent or a Python function, and a delivery of the wrong type is refused on the spot.

The mod comes with one, which reviews the Git changes in parts, verifies each finding and delivers a report, without changing files:

```text
/flow run review-changes
/flow run review-changes base=main
```

It uses up to 7 subagents, plus one for each step that has to be retried. The first use of `/flow` builds a small program and takes about a minute.

To create your own, see [How to create a flow](docs/FLOWS.md).

### Refine

At the end of a conversation, `/refine` asks Claude to look for a mistake that repeated, a correction of yours or something that worked. Claude proposes where to save it: memory, a skill, an agent or `CLAUDE.md`. The request tells Claude to write directly only to memory, and to wait for your OK for the rest.

## Safety and cost

- **Gates and the Python steps of a flow run without asking for permission.** That is why only you can start them.
- **Do not run a flow from a project you do not know without reading its `.claude/flows` folder.** A flow from the project takes precedence over one from the mod with the same name. There is a [planned improvement](https://github.com/alexkads/claude-prime/issues/2) to ask for your confirmation.
- **Autonomous mode and flows spend tokens from your account**, like any conversation. Start with the default limits.
- **The mod does not collect or send usage data.** It only uses the internet to install, to update and, on the first flow, to download the code it builds.

## Common problems

| What you see | What to do |
| --- | --- |
| `/prime` does not exist | Open a new session. Check with `claude plugin list` that the mod is enabled. |
| "Flows need Rust…" | Install [Rust](https://rustup.rs) and try again. |
| "Say the task… or set an /objective first" | `/autonomous` needs a task on the same line or an active objective. |
| A flow shows as "paused" | A step failed or a limit ran out. Fix the cause and use `/flow resume`, or give up with `/flow stop`. |
| A flow shows as "stopped" after you reopen the session | It does not continue in another session. Start it again. |
| Python has old variables | Use `/prime reset`. |

Found another problem? [Open an issue](https://github.com/alexkads/claude-prime/issues).

## Update and remove

To update, run both commands and open a new session:

```bash
claude plugin marketplace update claude-prime
```

```bash
claude plugin update prime@claude-prime
```

To remove:

```bash
claude plugin uninstall prime@claude-prime
```

**Coming from 0.4.0 or earlier?** Version 0.5.0 renamed everything to English. `/meta` is now `/objective`, `/portao` is `/gate`, `/autonomo` is `/autonomous`, `/fluxo` is `/flow` and `/refinar` is `/refine`. Your own flows move from `.claude/fluxos` to `.claude/flows`.

## More documentation

- [How to create a flow](docs/FLOWS.md)
- [How the mod works inside and how to change the code](docs/DEVELOPMENT.md)

## License

[MIT](LICENSE). `pa-factory`, used by the flows, comes from Prime Agent and is also MIT.
