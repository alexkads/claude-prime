"""Keeps the local metrics of the mod and sums them up. Nothing here uses the network.

stdin:  {"op": "record", "session", "model", "event"} | {"op": "report"} | {"op": "clear"}
stdout: {"written"} | {"file", "events", "groups"} | {"cleared"}

Only what is in EVENTS is written: numbers, yes or no, and words from a closed list. Anything else is refused,
so a command, a path or a text of the user has no way in. The same check runs on what is read.
"""
import json
import os
import sys

if os.name == "nt":
    json.load(sys.stdin)
    print(json.dumps({"written": False, "cleared": True, "file": "", "events": 0, "groups": []}))
    sys.exit()

import fcntl
import hashlib
import re
import statistics
import time
from collections import Counter
from contextlib import contextmanager
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
DATA = Path(os.environ.get("CLAUDE_PLUGIN_DATA") or Path.home() / ".cache" / "claude-prime")
FILE = DATA / "metrics.jsonl"
# The file before this one: past MAX_BYTES, the current one takes its place.
OLD = DATA / "metrics.old.jsonl"
MAX_BYTES = 5_000_000
MAX_NUMBER = 10 ** 12

NUMBER, YES_NO = "number", "yes or no"
EVENTS = {
    "gate": {"result": {"passed", "failed", "skipped", "error"}, "seconds": NUMBER, "attempt": NUMBER,
             "autonomous": YES_NO},
    "autonomous": {"why": {"rounds", "turns", "tokens", "minutes", "gate", "everyGatePassed", "objectiveCompleted",
                           "notAccepted", "asked", "pressedStop", "interrupted", "turnError", "sessionEnded",
                           "sessionTokens", "error"},
                   "rounds": NUMBER, "turns": NUMBER, "tokens": NUMBER, "seconds": NUMBER, "gates": NUMBER},
    "objective": {"result": {"created", "completed", "refused", "cleared"}, "tokens": NUMBER},
    "flow": {"result": {"completed", "failed", "paused", "stopped"}, "seconds": NUMBER, "steps": NUMBER,
             "failed": NUMBER},
    "python": {"result": {"done", "failed", "error"}, "seconds": NUMBER, "characters": NUMBER, "cut": YES_NO,
               "subagent": YES_NO},
    "limit": {"result": {"chosen", "unlimited", "reached", "raised", "stopped"}, "tokens": NUMBER},
}
COMMON = {
    "session": re.compile(r"[0-9a-f]{12}"),
    "version": re.compile(r"\d{1,4}\.\d{1,4}\.\d{1,4}|unknown"),
    # Other names may have the account of the user, as the ARN of Bedrock has.
    "model": re.compile(r"claude-[a-z0-9.-]{1,40}(\[1m\])?|other|unknown"),
}


def is_number(x):
    return type(x) is int and 0 <= x <= MAX_NUMBER


def fits(rule, value):
    if rule is NUMBER:
        return is_number(value)
    if rule is YES_NO:
        return type(value) is bool
    return isinstance(value, str) and value in rule


def is_valid(line):
    """Whether a line has exactly the fields of its event, and nothing that is not in the closed lists."""
    if not isinstance(line, dict) or not isinstance(line.get("kind"), str) or line["kind"] not in EVENTS:
        return False
    fields = EVENTS[line["kind"]]
    return (set(line) == {"at", "kind", *COMMON, *fields}
            and is_number(line["at"])
            and all(isinstance(line[k], str) and p.fullmatch(line[k]) for k, p in COMMON.items())
            and all(fits(rule, line[k]) for k, rule in fields.items()))


def version():
    try:
        found = json.loads((ROOT / ".claude-plugin" / "plugin.json").read_text())["version"]
        return found if COMMON["version"].fullmatch(found) else "unknown"
    except (OSError, ValueError, KeyError, TypeError):
        return "unknown"


@contextmanager
def locked():
    """Sessions that are open together write to the same file."""
    DATA.mkdir(parents=True, exist_ok=True)
    lock = os.open(DATA / "metrics.lock", os.O_CREAT | os.O_RDWR | os.O_NOFOLLOW, 0o600)
    try:
        fcntl.flock(lock, fcntl.LOCK_EX)
        yield
    finally:
        os.close(lock)


def record(request):
    model = request.get("model") or "unknown"
    line = {
        **request["event"],
        "at": int(time.time()),
        # Groups the events of a session without keeping its id.
        "session": hashlib.sha256(str(request["session"]).encode()).hexdigest()[:12],
        "version": version(),
        "model": model if COMMON["model"].fullmatch(model) else "other",
    }
    if not is_valid(line):
        return {"written": False}
    with locked():
        if FILE.exists() and FILE.stat().st_size >= MAX_BYTES:
            os.replace(FILE, OLD)
        # Only the user reads it, and a link in its place is not followed.
        file = os.open(FILE, os.O_CREAT | os.O_WRONLY | os.O_APPEND | os.O_NOFOLLOW, 0o600)
        with open(file, "a") as f:
            f.write(json.dumps(line) + "\n")
    return {"written": True}


def read():
    lines = []
    with locked():
        for path in (OLD, FILE):
            try:
                text = path.read_text(errors="replace")
            except FileNotFoundError:
                continue
            for raw in text.splitlines():
                try:
                    line = json.loads(raw)
                except ValueError:
                    continue
                if is_valid(line):
                    lines.append(line)
    return lines


def clear():
    with locked():
        for path in (FILE, OLD):
            path.unlink(missing_ok=True)
    return {"cleared": True}


def median(numbers):
    return round(statistics.median(numbers)) if numbers else None


def group_of(line):
    return line["version"], line["model"]


def objectives(lines):
    """Each objective created, as (group, completed, tokens or None). It belongs to where it ended, or got to."""
    found = []
    sessions = {}
    for line in lines:
        sessions.setdefault(line["session"], []).append(line)
    for events in sessions.values():
        opened = None
        for line in events:
            if line["kind"] != "objective" or line["result"] == "refused":
                continue
            if opened:
                completed = line["result"] == "completed"
                # A session that opens again may have lost the count.
                spent = line["tokens"] - opened["tokens"]
                found.append((group_of(line), completed, spent if completed and spent > 0 else None))
            opened = line if line["result"] == "created" else None
        if opened:
            found.append((group_of(events[-1]), False, None))
    return found


def report():
    lines = read()
    groups = {}
    for line in lines:
        groups.setdefault(group_of(line), []).append(line)
    ended = objectives(lines)
    result = []
    for group, events in groups.items():
        def of(kind):
            return [e for e in events if e["kind"] == kind]

        def count(kind, *results):
            return sum(e["result"] in results for e in of(kind))

        mine = [o for o in ended if o[0] == group]
        # The gates of autonomous mode are the ones that check finished work, and the only ones that count attempts.
        first = [g for g in of("gate") if g["autonomous"] and g["attempt"] == 1 and g["result"] in ("passed", "failed")]
        ran = [g for g in of("gate") if g["result"] in ("passed", "failed")]
        result.append({
            "version": group[0],
            "model": group[1],
            "last": max(e["at"] for e in events),
            "sessions": len({e["session"] for e in events}),
            "objectives": {"total": len(mine), "completed": sum(o[1] for o in mine),
                           "refused": count("objective", "refused"),
                           "tokens": median([o[2] for o in mine if o[2] is not None])},
            "autonomous": {"total": len(of("autonomous")), "why": Counter(e["why"] for e in of("autonomous")),
                           "tokens": median([e["tokens"] for e in of("autonomous")]),
                           "rounds": median([e["rounds"] for e in of("autonomous")])},
            "gates": {"total": len(ran), "first": len(first), "firstPassed": sum(g["result"] == "passed" for g in first),
                      "skipped": count("gate", "skipped"), "errors": count("gate", "error"),
                      "seconds": median([g["seconds"] for g in ran])},
            "flows": {"total": count("flow", "completed", "failed", "stopped"), "completed": count("flow", "completed"),
                      "failed": count("flow", "failed"), "paused": count("flow", "paused")},
            "python": {"total": len(of("python")), "failed": count("python", "failed", "error"),
                       "cut": sum(e["cut"] for e in of("python"))},
            "limit": {"reached": count("limit", "reached"), "raised": count("limit", "raised")},
        })
    result.sort(key=lambda g: g["last"], reverse=True)
    return {"file": str(FILE), "events": len(lines), "groups": result}


if __name__ == "__main__":
    asked = json.load(sys.stdin)
    print(json.dumps({"record": lambda: record(asked), "report": report, "clear": clear}[asked["op"]]()))
