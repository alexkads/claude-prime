"""Calls the flow program (Rust), one JSON in, one JSON out. The first time, it downloads the program, or
builds it where there is none ready."""

import json
import os
import sys

from messages import say

if os.name == "nt":
    print(json.dumps({"error": say(json.load(sys.stdin), "windows")}))
    sys.exit()

import difflib
import fcntl
import hashlib
import platform
import shutil
import subprocess
import tempfile
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
DATA = Path(os.environ.get("CLAUDE_PLUGIN_DATA") or Path.home() / ".cache" / "claude-prime")
RELEASES = "https://github.com/alexkads/claude-prime/releases/download"
DOWNLOAD_SECONDS = 120


def version():
    """Changes with the code, not only with the version number."""
    digest = hashlib.sha256()
    files = [ROOT / "Cargo.toml", ROOT / "Cargo.lock"]
    for folder in ("src", "crates"):
        files += [f for f in (ROOT / folder).rglob("*") if f.suffix == ".rs" or f.name == "Cargo.toml"]
    for name, file in sorted((f.relative_to(ROOT).as_posix(), f) for f in files):
        digest.update(name.encode() + b"\0" + file.read_bytes())
    return digest.hexdigest()[:16]


def program(request):
    ready = DATA / "program" / version() / "bin" / "prime-flow"
    if ready.exists():
        return ready
    DATA.mkdir(parents=True, exist_ok=True)
    with open(DATA / "building", "w") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        if not ready.exists():
            if not download(ready, request):
                build(ready.parent.parent, request)
            for old in (DATA / "program").iterdir():
                if old != ready.parent.parent:
                    shutil.rmtree(old, ignore_errors=True)
    return ready


def download(ready, request):
    """Puts the published program of this exact code in place. False: there is none, or no internet."""
    machine = {"aarch64": "arm64", "amd64": "x86_64"}.get(platform.machine().lower(), platform.machine().lower())
    name = f"prime-flow-{'macos' if sys.platform == 'darwin' else sys.platform}-{machine}"
    try:
        published = json.loads((ROOT / "programs.json").read_text())
    except (OSError, ValueError):
        return False
    expected = published["sha256"].get(name)
    if published["code"] != version() or not expected:
        return False
    ready.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=ready.parent) as folder:
        file = Path(folder) / name
        if not fetch(f"{RELEASES}/{published['release']}/{name}", file):
            return False
        if hashlib.sha256(file.read_bytes()).hexdigest() != expected:
            raise RuntimeError(say(request, "wrong_program"))
        file.chmod(0o755)
        file.replace(ready)
    return True


def fetch(url, file):
    curl = shutil.which("curl")  # first: the Python of python.org comes to macOS without certificates
    if curl:
        command = [curl, "-fsSL", "--connect-timeout", "10", "--max-time", str(DOWNLOAD_SECONDS), "-o", str(file), url]
        return subprocess.run(command, capture_output=True).returncode == 0
    try:
        with urllib.request.urlopen(url, timeout=10) as source, open(file, "wb") as target:
            shutil.copyfileobj(source, target)
        return True
    except OSError:
        return False


def build(target, request):
    cargo = shutil.which("cargo") or shutil.which("cargo", path=str(Path.home() / ".cargo" / "bin"))
    if not cargo:
        raise RuntimeError(say(request, "needs_rust"))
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
        raise RuntimeError(say(request, "did_not_build", error=r.stderr[-1500:]))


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


def unfinished(session):
    """The last run of this session, if it can still go on."""
    for run in sorted((DATA / "runs").glob("*"), reverse=True):
        try:
            if (run / "session").read_text() == session:
                state = json.loads((run / "state.json").read_text())
                return str(run) if state["status"] in ("running", "paused") else None
        except (OSError, ValueError):
            continue
    return None


def main():
    request = json.load(sys.stdin)
    if request.get("op") == "unfinished":
        print(json.dumps({"run": unfinished(request["session"])}))
        return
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
        r = subprocess.run([program(request)], input=json.dumps(request), capture_output=True, text=True)
    except (RuntimeError, OSError) as error:
        print(json.dumps({"error": str(error)}))
        return
    sys.stderr.write(r.stderr)
    output = r.stdout
    if request.get("op") == "start" and r.returncode == 0:
        response = json.loads(output)
        if "run" in response and request.get("session"):
            (Path(response["run"]) / "session").write_text(request["session"])
        refusal = response.get("refusal")
        if refusal:
            refusal.update(compare(refusal["shown"], refusal.pop("saved")))
            output = json.dumps(response)
    sys.stdout.write(output)
    sys.exit(r.returncode)


if __name__ == "__main__":
    main()
