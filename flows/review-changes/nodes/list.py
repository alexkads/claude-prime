import subprocess

PARTS = 6


def git(*args):
    r = subprocess.run(["git", *args], capture_output=True, text=True)
    if r.returncode != 0:
        raise ValueError(r.stderr.strip())
    return [name for name in r.stdout.split("\0") if name]


def split(inputs):
    """Splits the changed files into up to six parts, keeping neighbours together."""
    base = inputs["base"]
    if base.startswith("-"):
        raise ValueError(f"invalid base: {base}")
    changed = git("diff", "--name-only", "--relative", "-z", base, "--")
    untracked = git("ls-files", "--others", "--exclude-standard", "-z")
    files = sorted({*changed, *untracked})
    if not files:
        raise ValueError(f"no changes compared with {base}")
    size = -(-len(files) // PARTS)
    return {"parts": ["\n".join(files[i : i + size]) for i in range(0, len(files), size)]}
