"""Persistent Python REPL: one process per session (and per subagent).

Listens on a Unix socket. Each connection brings one cell as JSON and gets two lines back:
{"start": n} when the cell begins, and the result when it ends. Cells run one at a time, on the
main thread, so that the time limit and Stop can interrupt them.
"""
import ast
import atexit
import glob
import json
import linecache
import os
import select
import shutil
import signal
import socket
import subprocess
import sys
import threading
import time
import traceback
import types

MAX_OUTPUT = 12000
TAIL_IN_NOTICE = 2000


class TimeLimit(BaseException):
    pass


class Process:
    """A command started by bash(). Its output goes to a file, not into the context."""

    def __init__(self, command, number, folder, cwd, notify):
        self.command = command
        self.file = os.path.join(folder, "process-%d.log" % number)
        self._notice = os.path.join(folder, "notice-%d" % number)
        self._start = time.monotonic()
        with open(self.file, "wb") as output:
            self._p = subprocess.Popen(
                ["/bin/bash", "-c", command],
                stdin=subprocess.DEVNULL, stdout=output, stderr=subprocess.STDOUT,
                cwd=cwd, start_new_session=True,
            )
        self.pid = self._p.pid
        self._unreported = True
        with open(self._notice + ".waiting", "w", encoding="utf-8") as f:
            f.write(command)
        self.notify = notify

    @property
    def notify(self):
        """Whether the end of the command raises a notice. False for a server, which never ends."""
        return self._notify

    @notify.setter
    def notify(self, value):
        self._notify = value
        if not value:
            self._seen()

    def _seen(self):
        """The code already has the result: nothing to report."""
        self._unreported = False
        for end in (".waiting", ".json"):
            try:
                os.unlink(self._notice + end)
            except FileNotFoundError:
                pass

    def _report(self):
        """Once finished, leaves a notice file for the mod to collect."""
        if not self._unreported or self._p.poll() is None:
            return
        self._unreported = False
        with open(self.file, "rb") as f:
            f.seek(max(0, os.fstat(f.fileno()).st_size - TAIL_IN_NOTICE))
            end = f.read().decode("utf-8", "replace")
        with open(self._notice + ".tmp", "w", encoding="utf-8") as f:
            json.dump({"command": self.command, "code": self._p.returncode, "output": end,
                       "seconds": round(time.monotonic() - self._start), "file": self.file}, f)
        # The .json appears before the .waiting goes away: whoever looks never finds both missing.
        os.replace(self._notice + ".tmp", self._notice + ".json")
        os.unlink(self._notice + ".waiting")

    @property
    def code(self):
        """Exit code, or None while running."""
        code = self._p.poll()
        if code is not None:
            self._seen()
        return code

    @property
    def output(self):
        with open(self.file, encoding="utf-8", errors="replace") as f:
            return f.read()

    def wait(self, seconds=None):
        """Waits for the end and returns the process itself. Past the deadline, it keeps running."""
        try:
            self._p.wait(seconds)
            self._seen()
        except subprocess.TimeoutExpired:
            pass
        return self

    def stop(self):
        self._seen()
        for sig in (signal.SIGTERM, signal.SIGKILL):
            try:
                os.killpg(self.pid, sig)
            except (ProcessLookupError, PermissionError):
                break
            try:
                self._p.wait(2)
                break
            except subprocess.TimeoutExpired:
                continue
        return self

    def __repr__(self):
        state = "running" if self.code is None else "exited with %d" % self.code
        return "<Process %d %s: %s>" % (self.pid, state, self.command[:80])


class Kernel:
    def __init__(self, path, folder, parent, idle):
        self.path, self.folder, self.parent, self.idle = path, folder, parent, idle
        self.number = 0
        self.processes = []
        self.running = False
        self.in_cell = threading.Lock()  # while held, the code can still see the results by itself
        self.last_used = time.monotonic()
        self.module = types.ModuleType("__main__")
        self.module.__dict__.update(bash=self.bash, processes=self.processes)
        sys.modules["__main__"] = self.module

    def bash(self, command, cwd=None, notify=True):
        """Starts a command in the background and returns a Process."""
        process = Process(command, len(self.processes) + 1, self.folder, cwd, notify)
        self.processes.append(process)
        return process

    def shutdown(self):
        for p in self.processes:
            if p.code is None:
                p.stop()
        for end in (".sock", ".pid", ".lock"):
            try:
                os.unlink(self.path[:-5] + end)
            except FileNotFoundError:
                pass
        shutil.rmtree(self.folder, ignore_errors=True)

    def watch(self):
        """Exits when Claude Code ends, or when the REPL of a subagent sits idle."""
        while True:
            time.sleep(0.5)
            if self.in_cell.acquire(blocking=False):
                try:
                    for p in self.processes:
                        p._report()
                except OSError:
                    traceback.print_exc()
                finally:
                    self.in_cell.release()
            idle_for = time.monotonic() - self.last_used
            expired = self.idle and not self.running and idle_for > self.idle
            if expired or not alive(self.parent):
                self.shutdown()
                os._exit(0)

    def on_signal(self, number, _frame):
        if number == signal.SIGTERM:
            self.shutdown()
            os._exit(0)
        if self.running:
            raise TimeLimit() if number == signal.SIGALRM else KeyboardInterrupt()

    def run(self, code, timeout):
        name = "<cell-%d>" % self.number
        linecache.cache[name] = (len(code), None, code.splitlines(True), name)
        namespace = self.module.__dict__
        try:
            tree = ast.parse(code, name)
            last = None
            if tree.body and isinstance(tree.body[-1], ast.Expr):
                last = ast.Expression(tree.body.pop().value)
            self.running = True
            signal.setitimer(signal.ITIMER_REAL, timeout)
            exec(compile(tree, name, "exec"), namespace)
            if last is not None:
                value = eval(compile(last, name, "eval"), namespace)
                if value is not None:
                    namespace["_"] = value
                    print(value if isinstance(value, str) else repr(value))
            return None
        except TimeLimit:
            return "Ran past %g s and was interrupted. The variables are still there." % timeout
        except KeyboardInterrupt:
            return "Interrupted. The variables are still there."
        except BaseException as error:
            trace = error.__traceback__
            while trace and trace.tb_frame.f_code.co_filename == __file__:
                trace = trace.tb_next
            return "".join(traceback.format_exception(type(error), error, trace)).strip()
        finally:
            self.running = False
            signal.setitimer(signal.ITIMER_REAL, 0)

    def capture(self, code, timeout):
        """Redirects descriptors 1 and 2, to catch what child processes write too."""
        file = os.path.join(self.folder, "cell-%d.txt" % self.number)
        saved = os.dup(1), os.dup(2)
        with open(file, "wb") as target:
            os.dup2(target.fileno(), 1)
            os.dup2(target.fileno(), 2)
        try:
            error = self.run(code, timeout)
        finally:
            for stream in (sys.stdout, sys.stderr):
                try:
                    stream.flush()
                except (OSError, ValueError):
                    pass
            os.dup2(saved[0], 1)
            os.dup2(saved[1], 2)
            for fd in saved:
                os.close(fd)
        output, truncated = read_truncated(file)
        if not truncated:
            os.unlink(file)
        return {"cell": self.number, "output": output, "error": error,
                "file": file if truncated else None}

    def handle(self, connection):
        request = json.loads(connection.makefile("r", encoding="utf-8").readline())
        self.number += 1
        send(connection, {"start": self.number})
        end = threading.Event()

        def interrupt_on_hangup():
            # The client sends nothing else: readable here means it died (Stop).
            while not end.is_set():
                if select.select([connection], [], [], 0.2)[0] and not end.is_set():
                    os.kill(os.getpid(), signal.SIGINT)
                    return

        watcher = threading.Thread(target=interrupt_on_hangup, daemon=True)
        watcher.start()
        with self.in_cell:
            before = len(self.processes)
            try:
                response = self.capture(request["code"], request["timeout"])
            finally:
                end.set()
                watcher.join()
            for p in self.processes[before:]:
                p.code  # what began and ended in this cell raises no notice
            response["pending"] = len(glob.glob(os.path.join(self.folder, "notice-*")))
            response["commands"] = [p.command for p in self.processes if p._unreported]
        send(connection, response)

    def serve(self, server):
        for number in (signal.SIGINT, signal.SIGALRM, signal.SIGTERM):
            signal.signal(number, self.on_signal)
        atexit.register(self.shutdown)
        threading.Thread(target=self.watch, daemon=True).start()
        while True:
            connection, _ = server.accept()
            self.last_used = time.monotonic()
            with connection:
                try:
                    self.handle(connection)
                except (OSError, ValueError):
                    pass  # the client went away halfway; the next cell runs as usual
            self.last_used = time.monotonic()


def alive(pid):
    try:
        os.kill(pid, 0)
        return True
    except ProcessLookupError:
        return False
    except PermissionError:
        return True


def read_truncated(file):
    """Returns the start and the end of the output; the middle stays only in the file."""
    with open(file, "rb") as f:
        size = os.fstat(f.fileno()).st_size
        if size <= MAX_OUTPUT:
            return f.read().decode("utf-8", "replace"), False
        half = MAX_OUTPUT // 2
        head = f.read(half).decode("utf-8", "replace")
        f.seek(-half, os.SEEK_END)
        end = f.read().decode("utf-8", "replace")
    return "%s\n[... %d bytes cut ...]\n%s" % (head, size - 2 * half, end), True


def send(connection, data):
    connection.sendall((json.dumps(data, ensure_ascii=False) + "\n").encode())


def main():
    path, folder, parent, idle = sys.argv[1], sys.argv[2], int(sys.argv[3]), float(sys.argv[4])
    sys.argv = [""]
    sys.path[0] = ""  # imports from the project folder, not from the folder of this script
    server = socket.socket(socket.AF_UNIX)
    server.bind(path)
    server.listen(16)
    with open(path[:-5] + ".pid", "w") as f:
        f.write(str(os.getpid()))
    Kernel(path, folder, parent, idle).serve(server)


if __name__ == "__main__":
    main()
