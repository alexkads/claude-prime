"""Runs the function of a Python step in its own process, with a time limit."""

import json
import os
import signal
import subprocess
import sys
import tempfile
import traceback
from pathlib import Path


def function(request):
    """In the step process: what the function prints goes to stderr, and only the result to stdout."""
    output = os.fdopen(os.dup(1), "w")
    os.dup2(2, 1)
    file = Path(request["file"])
    # The project comes last: a json.py of the project must not replace the one of Python.
    sys.path[0] = str(file.parent)
    sys.path.append(request["cwd"])
    try:
        result = {"values": getattr(__import__(file.stem), request["function"])(request["inputs"])}
        text = json.dumps(result, allow_nan=False)
    except Exception as error:
        traceback.print_exc()
        text = json.dumps({"error": f"{type(error).__name__}: {error}"})
    output.write(text)
    output.close()


def main():
    text = sys.stdin.read()
    request = json.loads(text)
    if sys.argv[1:] == ["function"]:
        function(request)
        return
    from messages import say  # not at the top: a step can have its own messages.py

    # Files, not pipes: a process the function left behind would keep the pipe open.
    with tempfile.TemporaryFile("w+") as output, tempfile.TemporaryFile("w+", errors="replace") as errors:
        process = subprocess.Popen(
            [sys.executable, "-B", __file__, "function"],
            stdin=subprocess.PIPE,
            stdout=output,
            stderr=errors,
            cwd=request["cwd"],
            text=True,
            start_new_session=True,
        )
        Path(request["pid"]).write_text(str(process.pid))
        try:
            process.communicate(text, timeout=request["timeout"])
            timed_out = False
        except subprocess.TimeoutExpired:
            timed_out = True
        finally:
            try:
                os.killpg(process.pid, signal.SIGKILL)
            except (ProcessLookupError, PermissionError):
                pass
            process.wait()
            Path(request["pid"]).unlink(missing_ok=True)
        output.seek(0)
        errors.seek(0)
        result = output.read()
        if timed_out:
            result = json.dumps({"error": say(request, "ran_past", seconds=request["timeout"]), "timed_out": True})
        elif not result:
            result = json.dumps({"error": say(request, "exited", code=process.returncode, error=errors.read()[-1500:])})
        print(result)


if __name__ == "__main__":
    main()
