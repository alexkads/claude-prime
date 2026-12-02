"""Calls the flow program (Rust), building it the first time. One JSON in, one JSON out."""

import json
import os
import sys

if os.name == "nt":
    print(json.dumps({"error": "prime works on macOS and Linux, not on Windows."}))
    sys.exit()

import difflib
import fcntl
import hashlib
import shutil
import subprocess
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
DATA = Path(os.environ.get("CLAUDE_PLUGIN_DATA") or Path.home() / ".cache" / "claude-prime")


def version():
    """Changes with the code, not only with the version number."""
    digest = hashlib.sha256()
    for file in [ROOT / "Cargo.toml", ROOT / "Cargo.lock", *sorted((ROOT / "src").glob("*.rs"))]:
        digest.update(file.name.encode() + b"\0" + file.read_bytes())
    return digest.hexdigest()[:16]


def program():
    ready = DATA / "program" / version() / "bin" / "prime-flow"
    if ready.exists():
        return ready
    DATA.mkdir(parents=True, exist_ok=True)
    with open(DATA / "building", "w") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        if not ready.exists():
            build(ready.parent.parent)
    return ready


def build(target):
    cargo = shutil.which("cargo") or shutil.which("cargo", path=str(Path.home() / ".cargo" / "bin"))
    if not cargo:
        raise RuntimeError("Flows need Rust to build their program the first time: https://rustup.rs")
    env = {**os.environ, "PATH": f"{Path(cargo).parent}:{os.environ.get('PATH', '')}"}
    with tempfile.TemporaryDirectory() as build_dir:
        r = subprocess.run(
            [cargo, "install", "--path", str(ROOT), "--locked", "--quiet", "--root", str(target)],
            env={**env, "CARGO_TARGET_DIR": build_dir},
            cwd=ROOT,
            capture_output=True,
            text=True,
        )
    if r.returncode != 0:
        shutil.rmtree(target, ignore_errors=True)
        raise RuntimeError(f"The flow program did not build:\n{r.stderr[-1500:]}")
    for old in target.parent.iterdir():
        if old != target:
            shutil.rmtree(old, ignore_errors=True)


MAX_SHOWN = 60_000  # characters, in all the files of one request for approval


def contents(folder):
    if not folder:
        return {}
    paths = (p for p in Path(folder).rglob("*") if p.is_file() and "__pycache__" not in p.parts)
    return {str(p.relative_to(folder)): p.read_bytes() for p in paths}


def readable(data):
    """The lines of a file, or None when the screen could show something other than what it holds:
    binary, control characters, or the invisible ones that reorder or hide text."""
    try:
        text = data.decode("utf-8").replace("\r\n", "\n")
    except UnicodeDecodeError:
        return None
    if not all(c in "\n\t" or c.isprintable() for c in text):
        return None
    return text.removesuffix("\n").split("\n") if text else []


def compare(shown, saved):
    """What the user needs to see to approve `shown`. `hidden` are the files that do not fit or cannot
    be read: with any of them, the mod does not offer the button that approves."""
    new, old = contents(shown), contents(saved)
    files, hidden, room = [], [], MAX_SHOWN
    for name in sorted({*new, *old}):
        before, after = old.get(name), new.get(name)
        if before == after:
            change = "same"
        else:
            change = "new" if before is None else "removed" if after is None else "changed"
        file = {"name": name if name.isprintable() else ascii(name), "change": change, "diff": ""}
        files.append(file)
        if change in ("same", "removed"):
            continue
        size = len(before or b"") + len(after)
        lines = [readable(before or b""), readable(after)]
        if size > MAX_SHOWN or lines[1] is None or not name.isprintable():
            hidden.append(file["name"])
            continue
        # An approved file that cannot be read is compared with nothing: the new one appears whole.
        diff = difflib.unified_diff(lines[0] or [], lines[1], lineterm="")
        text = "\n".join(list(diff)[2:])
        room -= len(text)
        if room < 0:
            hidden.append(file["name"])
        else:
            file["diff"] = text
    return {"files": files, "hidden": hidden}


def main():
    request = json.load(sys.stdin)
    if "cwd" in request:
        request["root"] = str(DATA / "runs")
        request["approved"] = str(DATA / "approved")
        project = Path(request["cwd"]) / ".claude" / "flows"
        user = Path.home() / ".claude" / "flows"
        request["levels"] = [
            {"name": "project", "dir": str(project)},
            {"name": "user", "dir": str(user)},
            {"name": "prime", "dir": str(ROOT / "flows")},
        ]
        if project.resolve() == user.resolve():  # opened in the home folder: the flows are the user's own
            del request["levels"][0]
    try:
        r = subprocess.run([program()], input=json.dumps(request), capture_output=True, text=True)
    except (RuntimeError, OSError) as error:
        print(json.dumps({"error": str(error)}))
        return
    sys.stderr.write(r.stderr)
    output = r.stdout
    if request.get("op") == "start" and r.returncode == 0:
        response = json.loads(output)
        refusal = response.get("refusal")
        if refusal:
            refusal.update(compare(refusal["shown"], refusal.pop("saved")))
            output = json.dumps(response)
    sys.stdout.write(output)
    sys.exit(r.returncode)


if __name__ == "__main__":
    main()
