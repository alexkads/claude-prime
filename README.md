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

- Claude Code with support for mods (tested on versions 2.1.330 to 2.1.334);
- macOS or Linux; **it does not work on Windows**;
- Python 3.9 or newer, as the `python3` command.

In the terminal:

```bash
claude plugin install prime --marketplace alexkads/claude-prime
```

Open a new session. `/prime` shows that the mod is on. A line with **◆ Prime** appears above the prompt only while there is something open: autonomous mode, a flow, a gate or a background command running, or an objective that has not closed. Its Panel button opens the same panel as `/prime`.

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

To have Claude take the pending items of the project and work on them alone, one command is enough:

```text
/autonomous --pending
```

See [Pending items](#pending-items).

For a quick task, without an objective:

```text
/gate npm run lint
/autonomous --minutes 10 fix the lint errors
```

## Commands

| Command | What it does |
| --- | --- |
| `/objective <text>` | Sets the objective. Also `/objective pause`, `/objective resume` and `/objective clear`. |
| `/gate [--minutes N] <command>` | Adds a command that says whether the work is done. Also `/gate run`, `/gate remove <number>` and `/gate clear`. |
| `/autonomous [options] [task]` | Works without asking. Also `/autonomous stop`. |
| `/autonomous --pending [where]` | Finds the pending items of the project and works through them alone, one at a time. |
| `/flow` | Lists the flows and shows the one that is running. |
| `/flow run <name> [parameter=value]` | Starts a flow. |
| `/flow check <name>` | Shows the steps and points out errors, without running anything. |
| `/flow approve <name>` | Approves the current files of a flow that comes from the project. |
| `/flow stop` and `/flow resume` | Stops for good, or continues a paused flow. |
| `/refine [focus]` | Looks in the conversation for what is worth saving and proposes a small change. |
| `/prime` | Opens the panel. `/prime reset` clears the Python variables. |
| `/prime tokens [amount]` | Says how many tokens the session has used, or changes its limit: `/prime tokens 300k`. `/prime tokens off` takes the limit away. |
| `/prime metrics` | Sums up how the mod has been doing, if you turned that on. Also `/prime metrics on`, `/prime metrics off` and `/prime metrics clear`. |
| `/prime line` | Closes the line above the prompt, which then only appears while Prime is working, or brings it back for good. |
| `/prime language [language]` | Says which language the mod speaks, or changes it. |

You are the one who decides: Claude cannot create an objective or a gate, turn on autonomous mode or start a flow on its own.

The objective command is not called `/goal` because Claude Code already has a command with that name.

## What you see

- **The line above the prompt** appears only while something is open: autonomous mode, a flow, a gate or a background command running, or an objective that has not closed. A Python cell alone does not bring it, and a task that ended takes it away. It has the Panel button and, in autonomous mode, Stop.
  - If you close it, it only appears while Prime is working, in this session and in the next ones: not for an open objective. `/prime line` brings it back.
  - If you close it while Prime is working, it does not appear again in this session.
  - The rest keeps working, and the panel still has Stop.
- **A line at the end of each answer that used the Python of Prime** says how many times and for what.
- **The panel** has the activity of the session, with the time and how each thing ended: the Python cells, the background commands, the gates, the objective, autonomous mode and the flows. It also has the objective, the gates with the output of the one that failed, how much of each limit is used and the steps of the flow. From it you run the gates, stop autonomous mode and stop the flow. In the desktop app you can minimize it: it then shows only the essential.
- **Cards in the conversation**, in autonomous mode: the result of the gates at the end of each turn, and what it is waiting for when something runs in the background. Closing an objective also leaves a card, with the proof of each requirement. They are for you: Claude does not read them, and they spend no tokens. The last 30 stay, and so do the last 30 lines of answers.
- **A line under each Python cell** has what it is for and the last thing it printed, so you do not need to open the cell.
- **The right-click menu**, only in the desktop app: on a one-line command, "Add as gate"; on selected text, "Set as objective". They write the command in the prompt, and you send it.

Each app paints all this its own way.

## Between one task and the next

When a task ends (its objective closed, or autonomous mode stopped with no objective open), your next message starts a new one. Prime then leaves nothing of the old task in its way:

- The closed objective and the finished run of autonomous mode go away, from the line and from the panel. Their cards stay in the conversation.
- The gates stay, since you chose them, but lose their results: they run again for real.
- A `bash()` started before that, which ends later, goes to the panel and is not sent to Claude.
- `/autonomous <task>` with an objective that a run left open pauses that objective, so the two do not mix. `/objective resume` brings it back.
- In a task without an objective, gates that already passed before any file changed do not end it: Claude is told so once, and the next check decides.

## When you open the session again

You closed the app or the terminal, and opened the same conversation with `claude --resume`:

| Comes back | Does not come back |
| --- | --- |
| The objective, open, paused or closed, with its proof | Autonomous mode: it is off until you send `/autonomous` |
| The gates, in order, with their time and whether they passed the last time | The output of a gate that failed, and how many times it had failed |
| The limit of tokens of the session and how much was used |  |
| The flow that was running, paused: `/flow resume` continues it | The variables of the persistent Python, the cards in the conversation and the activity of the panel |

**Nothing runs because you opened the session.** A message says what came back, and `/prime` shows it. A gate only runs with `/gate run`, with the Run button, in autonomous mode, or when Claude asks to close the objective. It then runs for real, even if it had passed and no file has changed. A gate that was running when the session closed comes back as one that has not run.

What you removed stays removed. Another conversation inherits nothing, not even in the same project or after `/clear`. The mod keeps the last 100 conversations that had an objective or gates.

## Language

The mod speaks English, Brazilian Portuguese and Spanish: the panel, the cards, the buttons, the descriptions of the commands, the answers and the messages it sends to Claude for you. The names of the commands and of their options stay the same.

It finds your language by itself, in this order:

1. what you chose in the mod;
2. the `language` setting of Claude Code;
3. the language of the system: the macOS preferences, and then `LC_ALL`, `LC_MESSAGES` and `LANG`.

If your language is not one of the three, it speaks English. To change it, ask Claude ("put Prime in Spanish") or type:

```text
/prime language pt-BR
```

It takes `en`, `pt-BR`, `es` and `auto`, which goes back to following Claude Code and the system. The choice changes the open session at once and stays for the next ones.

## Each part in more detail

### Objective

The objective belongs to the session, and [comes back with it](#when-you-open-the-session-again). To close it, Claude has to list each requirement with its proof, and the gates run first. If a gate fails, the objective stays open.

Claude Code asks for your permission the first time Claude uses the `mcp__prime__objective` tool. Before you leave autonomous mode working alone, allow that tool, or the work waits for your answer.

Claude itself writes the proof, and the mod cannot tell whether it is good. The real check is the gate, so create one whenever you can.

### Gates

A gate passes when the command exits with code 0. In a Git project, a gate that passed does not run again until some file changes. A gate that failed always runs again.

`/gate run` runs them all now, without autonomous mode. A gate may run for 5 minutes. For a slower one, say how long: `/gate --minutes 20 npm run e2e`.

### Limit of tokens of the session

In your first message, before Claude begins, Prime asks how many new tokens the session may use. Choose one of the amounts, type another, such as `300k`, or choose no limit. If you close the question, the session has no limit.

Nobody has to be there: with no answer in 1 minute, the work goes on with no limit, and an answer that comes later counts from then on. If the session begins with `/autonomous`, which has its own limit of tokens, there is no question. `/prime tokens 300k` sets a limit at any time.

It counts the conversation, the subagents, autonomous mode and the flows. When the session gets to the limit, Prime asks again before anything else goes to Claude:

- **More tokens, or no limit**: the work goes on from where it was.
- **Stop here**, or closing the question: the answer ends there, autonomous mode stops and the flow waits for `/flow resume`. In your next message, Prime asks again.

The last answer from Claude, and those of subagents working at the same time, run to their end, so usage can go a little over the limit. The line above the prompt and the panel show how much is used. The limit comes back when you open the same session again. With `claude -p` nobody can answer, so there is no question.

New tokens are the ones explained below. They are not the price of the session: what is only sent again costs less, but it also counts toward the limits of your account.

### Autonomous mode

| Limit | Default | How to change it |
| --- | --- | --- |
| Times the mod tells Claude to continue | 3 | `--rounds 5` |
| Model responses | 12 | `--turns 30` |
| Time | 30 minutes | `--minutes 60` |
| New tokens, of the conversation and of its subagents | 80,000 | `--tokens 200000` |
| Retries per gate | 3 | fixed |
| Time for each gate | 5 minutes | `/gate --minutes 20 <command>`, up to 120 |

New tokens are the input, the output and the cache writes. What the conversation already had, and is only sent again, does not count. Here, the subagents of a flow do not count either: a flow has its own limits. They do count toward the limit of the session.

If something is still running in the background when a turn ends, autonomous mode waits for it before running the gates. It waits up to 10 minutes for a command, and until the time limit for a flow. Waiting does not use a round.

The limits are checked between turns. A turn that has begun runs to its end, so usage can go a little over the limit.

Claude Code permissions still apply. If Claude needs your authorization for something, the request appears as usual.

### Pending items

`/autonomous --pending` does in one command what would take three: it sets the objective "resolve the pending items of this project", turns on autonomous mode and tells Claude how to work.

1. Claude looks for the pending items. If you say where, it looks there first: `/autonomous --pending TODO.md`, `/autonomous --pending the issues with the label bug`. Otherwise it uses what exists, in this order: a file of pending items at the root (`TODO.md`, `PENDING.md`, `PENDENCIAS.md`, `BACKLOG.md`), the open GitHub issues assigned to you, `TODO` and `FIXME` comments in the code, and failing tests or lint.
2. It writes the numbered list before changing anything, the smallest and most certain first. What needs a decision of yours, an outside account or an action that cannot be undone goes in the list as blocked, with the reason.
3. It does one item at a time, and proves each with a test or a command before going to the next.
4. The objective only closes with one requirement per item: done with proof, or blocked with evidence.

Claude does not push, open pull requests, close issues or post comments here: it says what is ready for you to do. The gates you created still run at the end of each turn.

Its limits are larger, since it is a list and not one task: 10 rounds, 60 turns, 120 minutes and 400,000 tokens. The options change them as usual: `/autonomous --pending --minutes 60`. The limit of tokens of the session still applies.

If there is already an open or paused objective, the command refuses, so as not to replace it: use `/objective clear` first, or `/autonomous` to work on the current one.

### Persistent Python

Claude gets a Python where variables and functions stay between calls. It uses it to cross many files or read a large log. You do not have to do anything. Claude gives each cell a short title, and that is how Prime tells you what it is doing. The code goes through the normal Claude Code permission.

### Flows

A flow splits a job into steps. Each step is a subagent or a Python function, and a delivery of the wrong type is refused on the spot.

The mod comes with one, which reviews the Git changes in parts, verifies each finding and delivers a report, without changing files:

```text
/flow run review-changes
/flow run review-changes base=main
```

It uses up to 7 subagents, plus one for each step that has to be retried. The first use of `/flow` downloads a small program, of about 2 MB. If it cannot, it builds the program with [Rust](https://rustup.rs), which takes about a minute.

If the session closes halfway, the flow waits, paused. Open the same session again (`claude --resume`) and use `/flow resume`: the steps that had finished do not run again.

To create your own, see [How to create a flow](docs/FLOWS.md).

### Refine

At the end of a conversation, `/refine` asks Claude to look for a mistake that repeated, a correction of yours or something that worked. Claude proposes where to save it: memory, a skill, an agent or `CLAUDE.md`. The request tells Claude to write directly only to memory, and to wait for your OK for the rest.

### Metrics

To know whether a version of the mod works better than the one before, turn on the metrics with `/prime metrics on`. They are off until you do it, and Claude cannot turn them on.

- **What is kept:** how many objectives were completed, whether gates passed and how long they took, why autonomous mode stopped, how flows ended, whether Python cells failed, and what happened at the limit of tokens. Each line also has the time, the version of the mod, the model and a code that groups the events of a session.
- **What is never kept:** your messages, objectives, code, commands, outputs, names of flows or projects, and paths.
- **Where:** only on your computer, in the data folder of the mod, in a file that only your user can read. `/prime metrics` says which one. Past 5 MB, the oldest part goes away.
- **To stop:** `/prime metrics off` stops it in every session, the open ones included. `/prime metrics clear` deletes what was kept.

`/prime metrics` shows each version with each model apart. Different work gives different numbers, so compare versions only with many sessions. To know whether the mod is better than no mod, do the same task with it and without it.

## Safety and cost

- **Gates and the Python steps of a flow run without asking for permission.** That is why only you can start them.
- **The objective and the gates are kept on your computer**, in the Claude Code folder (`~/.claude/plugins/store`), in a file that only your user can read. They are never read from the project, so a repository cannot bring a gate with it. Whoever can write in that folder can also change the code of your mods: do not give Claude permission to write there.
- **A flow that comes from the project only runs after you approve it.** `/flow run` shows its steps, its files and what changed since your last approval, with a button that approves exactly those files and runs the flow. When a file cannot be shown whole, there is no button: read the folder in `.claude/flows` and use `/flow approve <name>`. If any file of the flow changes, it needs your approval again. The approval covers the folder of the flow, not other files of the project that its Python imports.
- **Autonomous mode and flows spend tokens from your account**, like any conversation. Start with the default limits, and with a limit of tokens for the session.
- **The mod never sends usage data.** It also keeps none, unless you turn on the [metrics](#metrics), which stay on your computer. It only uses the internet to install, to update and, on the first flow, to download its program from the releases of this repository. The mod only runs it if it matches the SHA-256 that came with the mod.

## Common problems

| What you see | What to do |
| --- | --- |
| `/prime` exists, but there is no ◆ Prime line | You closed it. `/prime line` brings it back. |
| There is no ◆ Prime line and `/prime` does not exist | Open a new session. Check with `claude plugin list` that the mod is enabled. |
| "Flows need a small program…" | Check the internet and try again, or install [Rust](https://rustup.rs) so that the mod builds it. |
| "…you have not approved its current files" | The flow comes from the project. Read what the card shows and use its button, or read the folder and use `/flow approve <name>`. |
| "prime works on macOS and Linux, not on Windows." | The scripts of the mod do not run on Windows. |
| "Say the task… or set an /objective first" | `/autonomous` needs a task on the same line or an active objective. |
| A flow shows as "paused" | A step failed, a limit ran out or the session closed. Fix the cause and use `/flow resume`, or give up with `/flow stop`. |
| `/flow resume` finds no flow after you closed the session | It only continues in the same session: open it with `claude --resume`. In another one, start it again. |
| Autonomous mode is off after you opened the session again | That is on purpose. The objective and the gates are there: use `/autonomous`. |
| "The objective and the gates were not saved…" | They work until you close the session, and may be missing when you open it again. The message has the reason: a full disk, for example. |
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

[MIT](LICENSE). [`prime-format`](crates/prime-format), which reads the flows, began as a copy of `pa-factory`, from Prime Agent, also MIT: its license is in the folder.
