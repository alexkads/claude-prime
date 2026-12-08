"""Runs a gate: the command that says whether the work is done.

stdin:  {"command", "cwd", "timeout", "previous", "language"}  (previous: the fingerprint of the last run, or null)
stdout: {"passed", "code", "output", "fingerprint", "skipped"}

If the workspace has not changed since the previous run, the command does not run again
("skipped": true). The mod only sends "previous" for a gate that passed. Outside a Git repository, it always runs.
With "only_fingerprint", nothing runs: it answers only {"fingerprint"}, to know later whether the work changed anything.
"""
import json
import os
import sys

from messages import say

if os.name == "nt":
    print(json.dumps({"skipped": False, "passed": False, "code": None, "fingerprint": None,
                      "output": say(json.load(sys.stdin), "windows")}))
    sys.exit()

import hashlib
import signal
import subprocess

MAX_OUTPUT = 6000
GIT = ["git", "--no-optional-locks", "-c", "core.fsmonitor=false", "-c", "diff.autoRefreshIndex=false"]
# Generated folders: the gate itself writes to them, and that is not a change in the work.
GENERATED = ["target", "node_modules", ".next", "dist", "__pycache__", ".pytest_cache"]
FILTER = ["--", "."] + [":(exclude,glob)**/%s/**" % p for p in GENERATED]


def git(cwd, *args):
    return subprocess.run(GIT + list(args), cwd=cwd, check=True, timeout=60,
                          stdout=subprocess.PIPE, stderr=subprocess.DEVNULL).stdout


def fingerprint(cwd):
    """Digest of the workspace content, or None when it cannot be known."""
    try:
        root = git(cwd, "rev-parse", "--show-toplevel").decode().rstrip("\n")
        digest = hashlib.sha256(git(root, "rev-parse", "HEAD"))
        digest.update(git(root, "diff", "--no-ext-diff", "--no-textconv", "--binary",
                          "--submodule=short", "--ignore-submodules=none", "HEAD", *FILTER))
        untracked = git(root, "ls-files", "--others", "--exclude-standard", "-z", *FILTER)
        for name in sorted(filter(None, untracked.split(b"\0"))):
            path = os.path.join(os.fsencode(root), name)
            digest.update(b"\0" + name + b"\0")
            if os.path.islink(path):
                digest.update(os.readlink(path))
            elif os.path.isfile(path):
                with open(path, "rb") as f:
                    for chunk in iter(lambda: f.read(1 << 20), b""):
                        digest.update(chunk)
        return digest.hexdigest()
    except (OSError, subprocess.SubprocessError):
        return None


def run(command, cwd, timeout, stopped):
    process = subprocess.Popen(["/bin/bash", "-c", command], cwd=cwd, start_new_session=True,
                               stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)

    def kill(*_):
        try:
            os.killpg(process.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass

    signal.signal(signal.SIGTERM, lambda *_: (kill(), os._exit(143)))
    try:
        output, _ = process.communicate(timeout=timeout)
        return process.returncode, output
    except subprocess.TimeoutExpired:
        kill()
        output, _ = process.communicate()
        return None, output + ("\n" + stopped).encode()


def main():
    request = json.load(sys.stdin)
    before = fingerprint(request["cwd"])
    if request.get("only_fingerprint"):
        json.dump({"fingerprint": before}, sys.stdout)
        return
    if before and before == request.get("previous"):
        json.dump({"skipped": True, "fingerprint": before}, sys.stdout)
        return
    code, output = run(request["command"], request["cwd"], request["timeout"],
                       say(request, "gate_stopped", seconds=request["timeout"]))
    text = output.decode("utf-8", "replace").strip()
    if len(text) > MAX_OUTPUT:
        text = say(request, "start_cut") + "\n" + text[-MAX_OUTPUT:]
    json.dump({"skipped": False, "passed": code == 0, "code": code, "output": text,
               "fingerprint": fingerprint(request["cwd"])}, sys.stdout, ensure_ascii=False)


if __name__ == "__main__":
    main()
