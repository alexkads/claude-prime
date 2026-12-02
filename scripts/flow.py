"""Calls the flow program (Rust), building it the first time. One JSON in, one JSON out."""

import fcntl
import hashlib
import json
import os
import shutil
import subprocess
import sys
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


def main():
    request = json.load(sys.stdin)
    if "cwd" in request:
        request["root"] = str(DATA / "runs")
        request["levels"] = [
            {"name": "project", "dir": str(Path(request["cwd"]) / ".claude" / "flows")},
            {"name": "user", "dir": str(Path.home() / ".claude" / "flows")},
            {"name": "prime", "dir": str(ROOT / "flows")},
        ]
    try:
        r = subprocess.run([program()], input=json.dumps(request), capture_output=True, text=True)
    except (RuntimeError, OSError) as error:
        print(json.dumps({"error": str(error)}))
        return
    sys.stderr.write(r.stderr)
    sys.stdout.write(r.stdout)
    sys.exit(r.returncode)


if __name__ == "__main__":
    main()
