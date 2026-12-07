#!/usr/bin/env python3
"""Runs the flows in real Claude Code sessions, where `claude plugin test` does not reach: only the real
Claude Code starts the subagents. It spends tokens of the account logged in (the haiku model).

    python3 tests/real_session.py [sum] [slow] [failure] [reopen]

It exits with 0 when every case passes. It waits for the events the session writes, never for a fixed time.
With DEBUG=1 it shows every event.
"""
import json
import os
import queue
import shutil
import signal
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SECONDS = 240  # how long each event may take

FLOWS = {
    "sum/machine.toml": """
format = 1
name = "sum"
version = 1
description = "Two subagents in parallel, between two Python steps"

[states.split]
entry = true
kind = "python"
run = "nodes.py:split"
outputs = { numbers = "list[int]" }
next = "double"

[states.double]
agent = { prompt = "double.md", model = "haiku" }
inputs = { number = "split.numbers" }
outputs = { doubled = "int" }
foreach = { over = "number", max = 2 }
retries = 1
next = "total"

[states.total]
kind = "python"
run = "nodes.py:total"
inputs = { doubled = "double.doubled" }
outputs = { text = "text" }
""",
    "sum/nodes.py": """
def split(inputs):
    return {"numbers": [20, 1]}


def total(inputs):
    return {"text": "the total is %d" % sum(inputs["doubled"])}
""",
    "sum/double.md": """
This checks how a delivery of the wrong type is refused. Do exactly two things, in this order:

1. Call the deliver tool with `doubled` set to the text "many", which is not a number. It is refused.
2. Call the deliver tool again with `doubled` set to the whole number {{number}} times 2.

Use no other tool.
""",
    "slow/machine.toml": """
format = 1
name = "slow"
version = 1
description = "A subagent that takes long until the file `go` exists"

[states.count]
entry = true
kind = "python"
run = "nodes.py:count"
outputs = { times = "int" }
next = "work"

[states.work]
agent = { prompt = "work.md", model = "haiku" }
inputs = { times = "count.times" }
outputs = { text = "text" }
""",
    "slow/nodes.py": """
from pathlib import Path


def count(inputs):
    with open("counted.txt", "a") as file:
        file.write("x")
    return {"times": len(Path("counted.txt").read_text())}
""",
    "slow/work.md": """
Run the command `sh work.sh` once, in the foreground, with the Bash tool. Then deliver `text` with the word
it prints.
""",
    "failure/machine.toml": """
format = 1
name = "failure"
version = 1
description = "A Python step that needs a file"

[states.read]
entry = true
kind = "python"
run = "nodes.py:read"
outputs = { text = "text" }
""",
    "failure/nodes.py": """
from pathlib import Path


def read(inputs):
    return {"text": "the file says " + Path("missing.txt").read_text()}
""",
}
WORK = "[ -f go ] || sleep 600\necho pineapple\n"
# It writes that it ran, and takes as long as the file `hold` exists: it ends by itself when the folder is deleted.
GATE = "echo x >> checked.txt\nwhile [ -f hold ]; do sleep 1; done\n"

# How /flow says each status, in the languages of the mod.
STATUS = {
    "paused": ("paused", "pausado", "en pausa"),
    "stopped": ("stopped", "parado", "detenido"),
    "completed": ("completed", "concluído", "completado"),
}
# How /prime says that autonomous mode is off.
OFF = ("off", "desligado", "apagado")


class Failure(Exception):
    pass


class Session:
    """A Claude Code session that takes messages while it works."""

    def __init__(self, folder, *options):
        self.id = None
        self.seen = []
        self.events = queue.Queue()
        self.process = subprocess.Popen(
            ["claude", "-p", "--plugin-dir", str(ROOT), "--model", "haiku", "--input-format", "stream-json",
             "--output-format", "stream-json", "--verbose", "--allowedTools", "Bash(sh work.sh)"] + list(options),
            cwd=str(folder), stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
            universal_newlines=True, start_new_session=True)
        threading.Thread(target=self.read, daemon=True).start()

    def read(self):
        for line in self.process.stdout:
            if os.environ.get("DEBUG"):
                print(line[:1500].rstrip())
            try:
                self.events.put(json.loads(line))
            except ValueError:
                pass
        self.events.put(None)

    def wait(self, what, accepts):
        """The next event that `accepts`."""
        end = time.monotonic() + SECONDS
        while True:
            try:
                event = self.events.get(timeout=max(0, end - time.monotonic()))
            except queue.Empty:
                raise Failure("no sign of %s in %d seconds" % (what, SECONDS))
            if event is None:
                raise Failure("the session ended before %s" % what)
            self.seen.append(event)
            self.id = event.get("session_id", self.id)
            if accepts(event):
                return event

    def send(self, text):
        message = {"type": "user", "message": {"role": "user", "content": text}}
        self.process.stdin.write(json.dumps(message) + "\n")
        self.process.stdin.flush()

    def command(self, text):
        """Sends a command of the mod and gives back its answer."""
        self.send(text)
        return self.wait("the answer of " + text,
                         lambda e: e["type"] == "result" and e.get("num_turns") == 0)["result"]

    def started(self):
        return self.wait("a subagent", lambda e: e.get("subtype") == "task_started")["task_id"]

    def ended(self, task):
        def is_end(event):
            return event.get("subtype") == "task_notification" and event["task_id"] == task

        # It can come before the answer of the command that ended it.
        return next(filter(is_end, self.seen), None) or self.wait("the end of the subagent", is_end)

    def idle(self):
        """The flow is no longer running: the mod clears its status line."""
        self.wait("the end of the flow", lambda e: e.get("subtype") == "ui_status"
                  and e.get("plugin") == "prime" and not e.get("text"))

    def told(self, text):
        """The result reached the conversation, and Claude answered about it."""
        self.wait("%r in the conversation" % text, lambda e: e["type"] == "result" and e.get("num_turns")
                  and text in e.get("result", ""))

    def expect(self, status):
        answer = self.command("/flow")
        if not any(word in answer.splitlines()[0] for word in STATUS[status]):
            raise Failure("/flow should say %s, and said: %s" % (status, answer))

    def end(self, sign=signal.SIGTERM):
        try:
            os.killpg(self.process.pid, sign)
            self.process.wait(20)
        except (ProcessLookupError, PermissionError, subprocess.TimeoutExpired):
            pass
        try:
            os.killpg(self.process.pid, signal.SIGKILL)
        except (ProcessLookupError, PermissionError):
            pass
        self.process.wait()
        self.process.stdin.close()


def sum_case(open_session, folder):
    """Two subagents in parallel: a wrong delivery is refused, the right one needs no permission."""
    s = open_session()
    s.command("/flow approve sum")
    s.command("/flow run sum")
    answers = []

    def collect(event):
        content = event.get("message", {}).get("content") if event["type"] == "user" else None
        answers.extend(c for c in content or [] if isinstance(c, dict) and c.get("type") == "tool_result")
        return event["type"] == "result" and event.get("num_turns") and "42" in event.get("result", "")

    s.wait("the total 42 in the conversation", collect)
    refused = [a for a in answers if a.get("is_error")]
    if len(refused) != 2 or "doubled" not in json.dumps(refused) or len(answers) != 4:
        raise Failure("two deliveries should be refused and two accepted: %s" % json.dumps(answers))
    s.expect("completed")


def slow_case(open_session, folder):
    """/flow stop ends the subagent."""
    s = open_session()
    s.command("/flow approve slow")
    s.command("/flow run slow")
    task = s.started()
    s.command("/flow stop")
    status = s.ended(task)["status"]
    if status != "stopped":
        raise Failure("the subagent ended as %s" % status)
    s.expect("stopped")


def failure_case(open_session, folder):
    """A step that fails pauses the flow, and /flow resume ends it."""
    s = open_session()
    s.command("/flow approve failure")
    s.command("/flow run failure")
    s.idle()
    s.expect("paused")
    (folder / "missing.txt").write_text("pineapple")
    s.command("/flow resume")
    s.told("pineapple")
    s.expect("completed")


def wait_for(file, text):
    end = time.monotonic() + SECONDS
    while not file.exists() or file.read_text() != text:
        if time.monotonic() > end:
            raise Failure("%s should have %r" % (file.name, text))
        time.sleep(0.1)


def reopen_case(open_session, folder):
    """The session ends halfway: opened again, the objective and the gates are there, nothing runs by itself,
    and /flow resume runs only what was missing."""
    for sign in (signal.SIGTERM, signal.SIGKILL):
        for name in ("counted.txt", "go", "checked.txt", "hold"):
            if (folder / name).exists():
                (folder / name).unlink()
        s = open_session()
        s.command("/objective write the report")
        s.command("/gate true")
        s.command("/gate --minutes 15 sh gate.sh")
        s.command("/gate false")
        s.command("/gate remove 3")
        s.command("/gate run")
        s.command("/flow approve slow")
        s.command("/flow run slow")
        s.started()
        s.command("/autonomous")
        (folder / "hold").touch()
        s.send("/gate run")
        wait_for(folder / "checked.txt", "x\nx\n")
        s.end(sign)
        (folder / "hold").unlink()

        other = open_session()
        answer = other.command("/prime")
        if "report" in answer or "gate.sh" in answer:
            raise Failure("another session has what is of the first: " + answer)
        other.end()

        s = open_session("--resume", s.id)
        s.expect("paused")
        lines = s.command("/prime").splitlines()
        gates = [line for line in lines if line[:1].isdigit()]
        # The gate that was running when the session ended has no result.
        if (not lines[0].endswith(": write the report") or len(gates) != 2 or gates[0] != "1. ✓ true"
                or not gates[1].startswith("2. · sh gate.sh (") or not lines[-1].endswith(OFF)):
            raise Failure("/prime in the session opened again said: " + "\n".join(lines))
        if (folder / "checked.txt").read_text() != "x\nx\n":
            raise Failure("a gate ran by itself")
        s.command("/objective clear")
        s.command("/gate clear")
        (folder / "go").touch()
        s.command("/flow resume")
        s.told("pineapple")
        s.expect("completed")
        if (folder / "counted.txt").read_text() != "x":
            raise Failure("the first step ran again")
        s.end()
        s = open_session("--resume", s.id)
        answer = s.command("/prime")
        if "report" in answer or "gate.sh" in answer:
            raise Failure("what was removed came back: " + answer)
        s.end()


CASES = {"sum": sum_case, "slow": slow_case, "failure": failure_case, "reopen": reopen_case}


def clean(folder):
    """What the sessions of this folder left: conversations, runs and approvals. The copy of the objective
    and the gates is in a file shared with other sessions: `reopen` takes its own away with /objective clear and
    /gate clear, and after a failure one stays there until newer sessions push it out."""
    config = Path(os.environ.get("CLAUDE_CONFIG_DIR") or Path.home() / ".claude")
    data = config / "plugins" / "data" / "prime-inline"
    for conversation in (config / "projects").glob("*-" + folder.name.replace("_", "-")):
        shutil.rmtree(str(conversation), ignore_errors=True)
    for run in (data / "runs").glob("*"):
        state = run / "state.json"
        if state.is_file() and str(folder) in state.read_text():
            shutil.rmtree(str(run), ignore_errors=True)
    approved = data / "approved" / str(folder).lstrip("/")
    shutil.rmtree(str(approved), ignore_errors=True)
    shutil.rmtree(str(folder), ignore_errors=True)


def run(name):
    folder = Path(tempfile.mkdtemp(prefix="prime-real-session-")).resolve()
    sessions = []

    def open_session(*options):
        sessions.append(Session(folder, *options))
        return sessions[-1]

    try:
        (folder / "work.sh").write_text(WORK)
        (folder / "gate.sh").write_text(GATE)
        for path, text in FLOWS.items():
            file = folder / ".claude" / "flows" / path
            file.parent.mkdir(parents=True, exist_ok=True)
            file.write_text(text.lstrip())
        CASES[name](open_session, folder)
    finally:
        for session in sessions:
            session.end()
        clean(folder)


def main():
    names = sys.argv[1:] or list(CASES)
    unknown = [n for n in names if n not in CASES]
    if unknown:
        sys.exit("There is no case %s. Use: %s" % (", ".join(unknown), ", ".join(CASES)))
    if not shutil.which("claude"):
        sys.exit("The claude command is missing. Install Claude Code: https://code.claude.com/docs")
    if subprocess.run(["claude", "auth", "status"], stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                      stderr=subprocess.DEVNULL).returncode != 0:
        sys.exit("Claude Code has no login here. Run: claude auth login")
    failed = []
    for name in names:
        start = time.monotonic()
        try:
            run(name)
            print("%s: passed in %d s" % (name, time.monotonic() - start), flush=True)
        except Failure as failure:
            failed.append(name)
            print("%s: FAILED. %s" % (name, failure), flush=True)
    if failed:
        sys.exit("Failed: " + ", ".join(failed))


if __name__ == "__main__":
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(143))
    main()
