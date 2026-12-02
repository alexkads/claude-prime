"""REPL client. Reads a JSON request from stdin and writes the JSON response to stdout.

  repl.py run       {"session", "agent", "code", "timeout", "parent", "cwd"}
  repl.py wait      {"session", "timeout"}   waits for a bash() to end without the model seeing it
  repl.py collect   {"session"}   hands over the ready notices, deletes them and counts the rest
  repl.py shutdown  {"session"}   closes every REPL of the session
"""
import json
import os
import sys

if os.name == "nt":
    print(json.dumps({"output": "", "error": "prime works on macOS and Linux, not on Windows."}))
    sys.exit()

import fcntl
import glob
import hashlib
import shutil
import signal
import socket
import subprocess
import tempfile
import time

HERE = os.path.dirname(os.path.abspath(__file__))
GRACE = 5  # seconds past the timeout before deciding that the kernel is stuck
SUBAGENT_IDLE = 900


def short(text):
    return hashlib.sha256(text.encode()).hexdigest()[:12]


def base():
    """A folder only for this user: whoever reaches the socket runs code as them."""
    folder = os.path.join(tempfile.gettempdir(), "prime-%d" % os.getuid())
    os.makedirs(folder, mode=0o700, exist_ok=True)
    info = os.lstat(folder)
    if os.path.islink(folder) or info.st_uid != os.getuid() or info.st_mode & 0o077:
        raise RuntimeError("%s is not a private folder of this user" % folder)
    return folder


def connect(path):
    connection = socket.socket(socket.AF_UNIX)
    try:
        connection.connect(path)
        return connection
    except (FileNotFoundError, ConnectionRefusedError):
        connection.close()
        return None


def open_kernel(root, request):
    """Connects to the kernel, creating it if needed. Returns (connection, is_new)."""
    path = root + ".sock"
    with open(root + ".lock", "w") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        connection = connect(path)
        if connection:
            return connection, False
        if os.path.exists(path):
            os.unlink(path)
        os.makedirs(root, mode=0o700, exist_ok=True)
        log_path = os.path.join(root, "kernel.log")
        idle = SUBAGENT_IDLE if request.get("agent") else 0
        with open(log_path, "wb") as log:
            process = subprocess.Popen(
                [sys.executable, os.path.join(HERE, "kernel.py"), path, root,
                 str(request["parent"]), str(idle)],
                stdin=subprocess.DEVNULL, stdout=log, stderr=log,
                cwd=request["cwd"], start_new_session=True, close_fds=True,
            )
        deadline = time.monotonic() + 15
        while time.monotonic() < deadline and process.poll() is None:
            connection = connect(path)
            if connection:
                return connection, True
            time.sleep(0.02)
        with open(log_path, errors="replace") as f:
            raise RuntimeError("The REPL did not start: " + f.read()[-2000:])


def kill(root):
    try:
        with open(root + ".pid") as f:
            pid = int(f.read())
    except (FileNotFoundError, ValueError):
        pid = None
    # Kills only if the socket still answers: an old pid may already belong to another program.
    connection = connect(root + ".sock") if pid else None
    if connection:
        connection.close()
        for sig in (signal.SIGTERM, signal.SIGKILL):
            try:
                os.kill(pid, sig)
                for _ in range(40):
                    time.sleep(0.05)
                    os.kill(pid, 0)
            except ProcessLookupError:
                break
    for end in (".sock", ".pid", ".lock"):
        try:
            os.unlink(root + end)
        except FileNotFoundError:
            pass


def root_of(request):
    return os.path.join(base(), "%s-%s" % (short(request["session"]), short(request.get("agent") or "")))


def kernel_alive(root):
    try:
        with open(root + ".pid") as f:
            os.kill(int(f.read()), 0)
        return True
    except (FileNotFoundError, ValueError, ProcessLookupError):
        return False


def wait(request):
    root = root_of(request)
    deadline = time.monotonic() + request["timeout"]
    while time.monotonic() < deadline:
        waiting = glob.glob(os.path.join(root, "notice-*.waiting"))
        if glob.glob(os.path.join(root, "notice-*.json")):
            return {"state": "ready"}
        if not waiting or not kernel_alive(root):
            return {"state": "nothing"}
        time.sleep(0.5)
    return {"state": "running"}


def collect(request):
    notices = []
    for file in sorted(glob.glob(os.path.join(root_of(request), "notice-*.json")), key=os.path.getmtime):
        try:
            with open(file, encoding="utf-8") as f:
                notices.append(json.load(f))
            os.unlink(file)
        except FileNotFoundError:
            pass  # the code saw the result at this very moment
    commands = []
    for file in sorted(glob.glob(os.path.join(root_of(request), "notice-*.waiting"))):
        try:
            with open(file, encoding="utf-8") as f:
                commands.append(f.read())
        except FileNotFoundError:
            pass  # it has just ended
    pending = len(glob.glob(os.path.join(root_of(request), "notice-*")))
    return {"notices": notices, "pending": pending, "commands": commands}


def run(request):
    root = root_of(request)
    connection, new = open_kernel(root, request)
    timeout = request["timeout"]
    with connection:
        connection.sendall((json.dumps({"code": request["code"], "timeout": timeout}) + "\n").encode())
        lines = connection.makefile("r", encoding="utf-8")
        lines.readline()  # the turn of this cell has come: only now does the clock start
        connection.settimeout(timeout + GRACE)
        try:
            line = lines.readline()
        except socket.timeout:
            kill(root)
            return {"output": "", "error": "The cell ran past %g s and did not accept the interrupt. "
                    "The REPL was restarted and the variables are lost." % timeout, "new": new}
    if not line:
        kill(root)
        return {"output": "", "error": "The REPL died during the cell and the variables are lost. "
                "The next call opens another one.", "new": new}
    return dict(json.loads(line), new=new)


def shutdown(request):
    prefix = os.path.join(base(), short(request["session"]) + "-")
    roots = {c[:-5] for c in glob.glob(prefix + "*.sock")}
    for root in roots:
        kill(root)
    for leftover in glob.glob(prefix + "*"):
        shutil.rmtree(leftover, ignore_errors=True) if os.path.isdir(leftover) else os.unlink(leftover)
    return {"closed": len(roots)}


def main():
    # Interrupted by Claude Code: exiting closes the connection, and the kernel interrupts the cell.
    signal.signal(signal.SIGTERM, lambda *_: os._exit(143))
    action = {"run": run, "wait": wait, "collect": collect, "shutdown": shutdown}[sys.argv[1]]
    try:
        response = action(json.load(sys.stdin))
    except (OSError, RuntimeError) as error:
        response = {"output": "", "error": str(error)}
    json.dump(response, sys.stdout, ensure_ascii=False)


if __name__ == "__main__":
    main()
