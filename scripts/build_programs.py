"""Builds the flow program for the four systems, for a release: python3 scripts/build_programs.py <tag> <folder>

It needs a Mac with rustup. The programs go to the folder, and their sums to programs.json, which the mod
uses to check what it downloads. The Linux ones are static and run on any distribution."""

import hashlib
import json
import os
import subprocess
import sys
import tempfile
from pathlib import Path

from flow import ROOT, version

TARGETS = {
    "prime-flow-macos-arm64": "aarch64-apple-darwin",
    "prime-flow-macos-x86_64": "x86_64-apple-darwin",
    "prime-flow-linux-x86_64": "x86_64-unknown-linux-musl",
    "prime-flow-linux-arm64": "aarch64-unknown-linux-musl",
}


def main():
    if len(sys.argv) != 3:
        sys.exit(__doc__)
    release, folder = sys.argv[1], Path(sys.argv[2])
    folder.mkdir(parents=True, exist_ok=True)
    subprocess.run(["rustup", "target", "add", *TARGETS.values()], check=True)
    sums = {}
    with tempfile.TemporaryDirectory() as build:
        build = os.environ.get("CARGO_TARGET_DIR") or build
        for name, target in TARGETS.items():
            # The messages of a panic carry the paths of the code: not those of whoever publishes.
            flags = [f"--remap-path-prefix={ROOT}=prime", f"--remap-path-prefix={Path.home()}=~"]
            if "linux" in target:
                flags += ["-Clinker=rust-lld", "-Clink-self-contained=yes"]
            subprocess.run(
                ["cargo", "build", "--release", "--locked", "--target", target],
                env={**os.environ, "CARGO_TARGET_DIR": build, "CARGO_ENCODED_RUSTFLAGS": "\x1f".join(flags)},
                cwd=ROOT,
                check=True,
            )
            program = (Path(build) / target / "release" / "prime-flow").read_bytes()
            (folder / name).write_bytes(program)
            sums[name] = hashlib.sha256(program).hexdigest()
    published = {"release": release, "code": version(), "sha256": sums}
    (ROOT / "programs.json").write_text(json.dumps(published, indent=2) + "\n")
    print(f"Sums in programs.json. Publish the programs: gh release create {release} {folder}/prime-flow-*")


if __name__ == "__main__":
    main()
