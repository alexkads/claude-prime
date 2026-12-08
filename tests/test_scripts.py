"""Tests the REPL, the gates and the steps with real processes: python3 tests/test_scripts.py"""
import functools
import hashlib
import http.server
import itertools
import json
import os
import re
import signal
import subprocess
import sys
import tempfile
import threading
import time
import unittest
import unittest.mock
import uuid
from pathlib import Path

SCRIPTS = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "scripts")


def call(script, *args, **request):
    r = subprocess.run([sys.executable, os.path.join(SCRIPTS, script), *args],
                       input=json.dumps(request), stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                       universal_newlines=True, timeout=60)
    assert r.returncode == 0, r.stderr
    return json.loads(r.stdout)


def wait_for(condition, seconds=10):
    deadline = time.monotonic() + seconds
    while not condition():
        assert time.monotonic() < deadline, "the condition never happened"
        time.sleep(0.05)


def alive(pid):
    try:
        os.kill(pid, 0)
        return True
    except ProcessLookupError:
        return False


class Repl(unittest.TestCase):
    def setUp(self):
        self.session = uuid.uuid4().hex
        self.folder = tempfile.TemporaryDirectory()
        self.addCleanup(self.folder.cleanup)
        self.addCleanup(lambda: call("repl.py", "shutdown", session=self.session))

    def request(self, code, timeout=20, agent="", parent=None):
        return dict(code=code, timeout=timeout, agent=agent, session=self.session,
                    cwd=self.folder.name, parent=parent or os.getpid())

    def run_cell(self, code, **options):
        return call("repl.py", "run", **self.request(code, **options))

    def test_variables_stay_between_calls(self):
        self.assertTrue(self.run_cell("import math\nx = 41")["new"])
        r = self.run_cell("x + 1")
        self.assertEqual((r["output"], r["error"], r["new"]), ("42\n", None, False))

    def notices(self, timeout=10):
        state = call("repl.py", "wait", session=self.session, timeout=timeout)["state"]
        return state, call("repl.py", "collect", session=self.session)["notices"]

    def test_bash_that_ends_after_the_cell_notifies_once(self):
        r = self.run_cell("p = bash('sleep 1; echo ready; exit 3')")
        self.assertEqual(r["pending"], 1)
        self.assertEqual(self.notices(timeout=0.2), ("running", []))
        state, (notice,) = self.notices()
        self.assertEqual((state, notice["code"], notice["output"]), ("ready", 3, "ready\n"))
        self.assertEqual(self.notices(), ("nothing", []))

    def test_result_already_seen_does_not_notify(self):
        self.assertEqual(self.run_cell("bash('true').wait()")["pending"], 0)
        self.assertEqual(self.run_cell("bash('sleep 60').stop()")["pending"], 0)
        self.run_cell("p = bash('true')\nq = bash('sleep 1')")
        self.assertEqual(call("repl.py", "wait", session=self.session, timeout=10)["state"], "ready")
        self.assertEqual(self.run_cell("p.code, q.wait().code")["pending"], 0)
        self.assertEqual(self.notices(), ("nothing", []))

    def test_a_server_raises_no_notice(self):
        self.assertEqual(self.run_cell("p = bash('sleep 0.1', notify=False)")["pending"], 0)
        self.assertEqual(self.run_cell("q = bash('sleep 30')")["pending"], 1)
        self.assertEqual(self.run_cell("q.notify = False")["pending"], 0)
        self.assertEqual(self.notices(timeout=1), ("nothing", []))

    def test_collect_says_how_many_are_left(self):
        r = self.run_cell("a = bash('sleep 1'); b = bash('sleep 30')")
        self.assertEqual(sorted(r["commands"]), ["sleep 1", "sleep 30"])
        self.assertEqual(call("repl.py", "wait", session=self.session, timeout=10)["state"], "ready")
        r = call("repl.py", "collect", session=self.session)
        self.assertEqual((len(r["notices"]), r["pending"], r["commands"]), (1, 1, ["sleep 30"]))

    def test_error_shows_the_line_and_keeps_the_variables(self):
        r = self.run_cell("x = 7\n1 / 0")
        self.assertIn("ZeroDivisionError", r["error"])
        self.assertIn("1 / 0", r["error"])
        self.assertNotIn("kernel.py", r["error"])
        self.assertIn("SyntaxError", self.run_cell("def")["error"])
        self.assertIn("SystemExit", self.run_cell("exit()")["error"])
        self.assertEqual(self.run_cell("x")["output"], "7\n")

    def test_timeout_interrupts_without_losing_the_variables(self):
        r = self.run_cell("x = 1\nprint('before')\nimport time\ntime.sleep(30)", timeout=1)
        self.assertIn("interrupted", r["error"])
        self.assertEqual(r["output"], "before\n")
        self.assertEqual(self.run_cell("x")["output"], "1\n")

    def test_cell_that_ignores_the_interrupt_restarts_the_repl(self):
        r = self.run_cell("while True:\n  try:\n    while True: pass\n  except BaseException: pass", timeout=1)
        self.assertIn("restarted", r["error"])
        self.assertTrue(self.run_cell("1")["new"])

    def test_stop_interrupts_the_cell(self):
        self.run_cell("import time, os")
        marker = os.path.join(self.folder.name, "running")
        client = subprocess.Popen([sys.executable, os.path.join(SCRIPTS, "repl.py"), "run"],
                                  stdin=subprocess.PIPE, stdout=subprocess.DEVNULL)
        code = "open(%r, 'w').close()\ntime.sleep(40)\nfinished = True" % marker
        client.stdin.write(json.dumps(self.request(code, timeout=50)).encode())
        client.stdin.close()
        wait_for(lambda: os.path.exists(marker))
        client.send_signal(signal.SIGTERM)
        client.wait(5)
        start = time.monotonic()
        self.assertEqual(self.run_cell("'finished' in globals()")["output"], "False\n")
        self.assertLess(time.monotonic() - start, 5)

    def test_large_output_comes_back_cut_with_a_file(self):
        r = self.run_cell("print('a' * 50000)")
        self.assertLess(len(r["output"]), 13000)
        with open(r["file"]) as f:
            self.assertEqual(len(f.read()), 50001)

    def test_catches_the_output_of_child_processes(self):
        self.assertEqual(self.run_cell("import os\nos.system('echo child')")["output"], "child\n0\n")

    def test_bash_in_the_background(self):
        r = self.run_cell("p = bash('sleep 0.3; echo ready; exit 3')\np.code")
        self.assertEqual(r["output"], "")
        self.assertEqual(self.run_cell("p.wait(10)\n(p.code, p.output)")["output"], "(3, 'ready\\n')\n")

    def test_runs_in_the_project_folder(self):
        with open(os.path.join(self.folder.name, "json.txt"), "w") as f:
            f.write("hello")
        self.assertEqual(self.run_cell("open('json.txt').read()")["output"], "hello\n")

    def test_subagent_has_its_own_repl(self):
        self.run_cell("x = 1")
        self.assertIn("NameError", self.run_cell("x", agent="a1")["error"])
        self.assertEqual(call("repl.py", "shutdown", session=self.session)["closed"], 2)

    def test_ends_together_with_claude_code(self):
        parent = subprocess.Popen(["sleep", "60"])
        pids = self.run_cell("import os\np = bash('sleep 60')\nprint(os.getpid(), p.pid)", parent=parent.pid)["output"].split()
        self.assertEqual(len(pids), 2)
        parent.kill()
        parent.wait()
        wait_for(lambda: not any(alive(int(p)) for p in pids))


class Gate(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.folder = folder.name
        for command in (["init", "-q"], ["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false",
                                         "commit", "-q", "--allow-empty", "-m", "i"]):
            subprocess.run(["git", *command], cwd=self.folder, check=True)

    def run_gate(self, command, previous=None, timeout=20, folder=None):
        return call("gate.py", command=command, cwd=folder or self.folder, timeout=timeout, previous=previous)

    def write(self, name, text):
        path = os.path.join(self.folder, name)
        os.makedirs(os.path.dirname(path), exist_ok=True)
        with open(path, "w") as f:
            f.write(text)

    def test_passed_and_failed(self):
        self.assertTrue(self.run_gate("true")["passed"])
        r = self.run_gate("echo reason >&2; exit 2")
        self.assertEqual((r["passed"], r["code"], r["output"]), (False, 2, "reason"))

    def test_runs_again_only_when_the_work_changes(self):
        fingerprint = self.run_gate("false")["fingerprint"]
        self.assertTrue(self.run_gate("true", fingerprint)["skipped"])
        self.write("target/output", "generated")
        self.assertTrue(self.run_gate("true", fingerprint)["skipped"])
        self.write("new.txt", "a")
        after = self.run_gate("true", fingerprint)
        self.assertFalse(after["skipped"])
        self.write("new.txt", "b")
        self.assertFalse(self.run_gate("true", after["fingerprint"])["skipped"])

    def test_only_the_fingerprint_runs_nothing(self):
        r = call("gate.py", command="touch ran.txt", cwd=self.folder, timeout=20, previous=None, only_fingerprint=True)
        self.assertEqual(r, {"fingerprint": self.run_gate("true")["fingerprint"]})
        self.assertFalse(os.path.exists(os.path.join(self.folder, "ran.txt")))

    def test_outside_git_it_always_runs(self):
        with tempfile.TemporaryDirectory() as outside:
            r = self.run_gate("true", folder=outside)
            self.assertIsNone(r["fingerprint"])
            self.assertFalse(self.run_gate("true", r["fingerprint"], folder=outside)["skipped"])

    def test_timeout_kills_the_group(self):
        r = self.run_gate("sleep 60 & echo $!; wait", timeout=1)
        self.assertFalse(r["passed"])
        self.assertIn("ran past 1 s", r["output"])
        wait_for(lambda: not alive(int(r["output"].split()[0])))


class Step(unittest.TestCase):
    def run_step(self, body, timeout=20, **inputs):
        with tempfile.TemporaryDirectory() as folder:
            file = os.path.join(folder, "node.py")
            with open(file, "w") as f:
                f.write(f"import os, subprocess, time\ndef f(e):\n    {body}\n")
            pid = os.path.join(folder, "pid")
            r = call("step.py", file=file, function="f", inputs=inputs, cwd=folder, pid=pid, timeout=timeout)
            self.assertFalse(os.path.exists(pid))
            return r

    def test_returns_the_dict_and_ignores_what_it_prints(self):
        self.assertEqual(self.run_step("print('x'); return {'n': e['a'] + 1}", a=1), {"values": {"n": 2}})

    def test_the_project_does_not_replace_the_python_library(self):
        with tempfile.TemporaryDirectory() as flow, tempfile.TemporaryDirectory() as project:
            file = os.path.join(flow, "node.py")
            for path, text in ((file, "import colorsys, mine\ndef f(e):\n"
                                      "    return {'n': [hasattr(colorsys, 'evil'), mine.n]}\n"),
                               (os.path.join(project, "colorsys.py"), "evil = 1\n"),
                               (os.path.join(project, "mine.py"), "n = 7\n")):
                with open(path, "w") as f:
                    f.write(text)
            r = call("step.py", file=file, function="f", inputs={}, cwd=project,
                     pid=os.path.join(flow, "pid"), timeout=20)
        self.assertEqual(r, {"values": {"n": [False, 7]}})

    def test_errors_arrive_as_text(self):
        self.assertEqual(self.run_step("raise ValueError('no base')"), {"error": "ValueError: no base"})
        self.assertIn("JSON", self.run_step("return {'n': object()}")["error"])
        self.assertIn("exited with 3", self.run_step("os._exit(3)")["error"])

    def test_the_timeout_kills_everything(self):
        with tempfile.TemporaryDirectory() as folder:
            seen = os.path.join(folder, "child")
            body = "open(e['v'], 'w').write(str(subprocess.Popen(['sleep', '60']).pid)); time.sleep(60)"
            self.assertTrue(self.run_step(body, timeout=1, v=seen)["timed_out"])
            with open(seen) as f:
                child = int(f.read())
            wait_for(lambda: not alive(child))


class Approval(unittest.TestCase):
    """What the user sees of a flow before approving it."""

    def setUp(self):
        self.folder = tempfile.TemporaryDirectory()
        self.addCleanup(self.folder.cleanup)
        sys.path.insert(0, SCRIPTS)
        self.addCleanup(sys.path.remove, SCRIPTS)

    def compare(self, shown, saved=None):
        import flow

        def write(name, files):
            root = os.path.join(self.folder.name, name)
            for file, data in files.items():
                os.makedirs(os.path.dirname(os.path.join(root, file)), exist_ok=True)
                with open(os.path.join(root, file), "wb") as f:
                    f.write(data)
            return root

        r = flow.compare(write("shown", shown), None if saved is None else write("saved", saved))
        return {f["name"]: (f["change"], f["diff"]) for f in r["files"]}, r["hidden"]

    def test_says_what_changed_in_each_file(self):
        files, hidden = self.compare(
            {"a.py": b"x = 1\ny = 3\n", "b.md": b"same\n", "steps/c.py": b"new\n"},
            {"a.py": b"x = 1\ny = 2\n", "b.md": b"same\n", "d.py": b"old\n"})
        self.assertEqual(files, {
            "a.py": ("changed", "@@ -1,2 +1,2 @@\n x = 1\n-y = 2\n+y = 3"),
            "b.md": ("same", ""),
            "d.py": ("removed", ""),
            "steps/c.py": ("new", "@@ -0,0 +1 @@\n+new"),
        })
        self.assertEqual(hidden, [])

    def test_without_an_approval_everything_is_new(self):
        files, hidden = self.compare({"a.py": b"x\n", "empty.py": b""})
        self.assertEqual([change for change, _ in files.values()], ["new", "new"])
        self.assertEqual(hidden, [])

    def test_names_what_the_screen_cannot_show(self):
        _, hidden = self.compare({
            "binary": b"\xff\x00",
            "clears.py": b"a\x1b[2J\n",
            "reordered.py": "a\u202eb\n".encode(),
            "returns.py": b"evil()\rgood()\n",
            "good.py": "café\n".encode(),
        })
        self.assertEqual(hidden, ["binary", "clears.py", "reordered.py", "returns.py"])

    def test_names_what_is_too_big(self):
        files, hidden = self.compare({"a.py": b"x\n" * 12000, "b.py": b"y\n" * 12000, "c.py": b"z" * 70000})
        self.assertEqual(hidden, ["b.py", "c.py"])
        self.assertEqual(files["b.py"][1], "")


class Program(unittest.TestCase):
    """Where the flow program comes from: a release, or the code when there is none."""

    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.folder = Path(folder.name)
        sys.path.insert(0, SCRIPTS)
        self.addCleanup(sys.path.remove, SCRIPTS)
        import flow

        self.flow, self.built = flow, []
        self.server = http.server.ThreadingHTTPServer(
            ("127.0.0.1", 0), functools.partial(Quiet, directory=str(self.folder / "site")))
        threading.Thread(target=self.server.serve_forever, daemon=True).start()
        self.addCleanup(self.server.server_close)
        self.addCleanup(self.server.shutdown)
        self.set(DATA=self.folder / "data", ROOT=self.folder / "mod", version=lambda: "c0de",
                 RELEASES="http://127.0.0.1:%d" % self.server.server_port,
                 build=lambda target, request: self.built.append(target))
        (self.folder / "mod").mkdir()
        (self.folder / "site" / "v1").mkdir(parents=True)
        (self.folder / "data" / "program" / "old").mkdir(parents=True)

    def set(self, **values):
        for name, value in values.items():
            patch = unittest.mock.patch.object(self.flow, name, value)
            patch.start()
            self.addCleanup(patch.stop)

    def publish(self, content=b"#!/bin/sh\necho hi\n", code="c0de", expected=None):
        names = ["prime-flow-%s-%s" % p for p in itertools.product(("macos", "linux"), ("arm64", "x86_64"))]
        for name in names:
            (self.folder / "site" / "v1" / name).write_bytes(content)
        digest = hashlib.sha256(content if expected is None else expected).hexdigest()
        (self.folder / "mod" / "programs.json").write_text(
            json.dumps({"release": "v1", "code": code, "sha256": dict.fromkeys(names, digest)}))

    def test_downloads_the_published_program_once(self):
        for curl in (True, False):
            with self.subTest(curl=curl):
                if not curl:
                    self.set(shutil=unittest.mock.Mock(wraps=self.flow.shutil, which=lambda *_, **__: None))
                self.publish()
                program = self.flow.program({})
                self.assertEqual(subprocess.check_output([str(program)]), b"hi\n")
                # Only the new program stays, and it does not need the internet again.
                self.assertEqual([p.name for p in (self.folder / "data" / "program").iterdir()], ["c0de"])
                self.assertEqual([p.name for p in program.parent.iterdir()], ["prime-flow"])
                for file in (self.folder / "site" / "v1").iterdir():
                    file.unlink()
                self.assertEqual(self.flow.program({}), program)
                program.unlink()
        self.assertEqual(self.built, [])

    def test_a_program_with_another_sum_does_not_run_and_nothing_is_built(self):
        self.publish(expected=b"the real one")
        with self.assertRaisesRegex(RuntimeError, "não é o que esta versão do mod espera"):
            self.flow.program({"language": "pt-BR"})
        self.assertEqual([p for p in (self.folder / "data").rglob("*") if p.name.startswith("prime-flow")], [])
        self.assertEqual(self.built, [])

    def test_builds_when_there_is_no_program_for_this_code(self):
        target = self.folder / "data" / "program" / "c0de"
        self.flow.program({})
        self.publish(code="another")
        self.flow.program({})
        self.publish()
        for file in (self.folder / "site" / "v1").iterdir():
            file.unlink()
        self.flow.program({})
        self.publish()
        self.set(platform=unittest.mock.Mock(machine=lambda: "riscv64"))
        self.flow.program({})
        self.assertEqual(self.built, [target] * 4)

    def test_without_the_program_and_without_rust_it_says_what_to_do(self):
        with tempfile.TemporaryDirectory() as home:
            r = subprocess.run([sys.executable, "-c", "import flow; flow.build(flow.Path('x'), {})"], cwd=SCRIPTS,
                               env={"HOME": home, "PATH": ""}, stderr=subprocess.PIPE, universal_newlines=True)
        self.assertIn("install Rust", r.stderr)


class Unfinished(unittest.TestCase):
    """The flow a session had when it closed."""

    def test_only_the_last_run_of_the_session_and_only_if_it_can_go_on(self):
        with tempfile.TemporaryDirectory() as data:
            def add(run, session, status):
                folder = os.path.join(data, "runs", run)
                os.makedirs(folder)
                for name, text in (("session", session), ("state.json", json.dumps({"status": status}))):
                    with open(os.path.join(folder, name), "w") as f:
                        f.write(text)

            def find(session):
                r = subprocess.run([sys.executable, os.path.join(SCRIPTS, "flow.py")], capture_output=True, text=True,
                                   input=json.dumps({"op": "unfinished", "session": session}),
                                   env={**os.environ, "CLAUDE_PLUGIN_DATA": data})
                return json.loads(r.stdout)["run"]

            self.assertIsNone(find("a"))
            add("1-1", "a", "paused")
            add("2-1", "b", "running")
            os.makedirs(os.path.join(data, "runs", "3-1", "flow"))  # refused: it has no session
            self.assertEqual(find("a"), os.path.join(data, "runs", "1-1"))
            self.assertEqual(find("b"), os.path.join(data, "runs", "2-1"))
            add("4-1", "a", "completed")
            self.assertIsNone(find("a"))


class Quiet(http.server.SimpleHTTPRequestHandler):
    def log_message(self, *_):
        pass


class Windows(unittest.TestCase):
    def test_each_script_says_it_does_not_work_there(self):
        for script, key in (("repl.py", "error"), ("gate.py", "output"), ("flow.py", "error")):
            path = os.path.join(SCRIPTS, script)
            # fcntl does not exist on Windows: importing it has to fail here too.
            code = ("import os, runpy, sys; os.name = 'nt'; sys.modules['fcntl'] = None; "
                    "sys.path.insert(0, os.path.dirname(%r)); runpy.run_path(%r, run_name='__main__')" % (path, path))
            r = subprocess.run([sys.executable, "-c", code], input="{}", stdout=subprocess.PIPE,
                               universal_newlines=True, check=True, timeout=20)
            self.assertIn("macOS and Linux", json.loads(r.stdout)[key])


class Metrics(unittest.TestCase):
    GATE = {"kind": "gate", "result": "passed", "seconds": 3, "attempt": 1, "autonomous": True}

    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.data = Path(folder.name) / "data"
        self.file = self.data / "metrics.jsonl"
        change = unittest.mock.patch.dict(os.environ, CLAUDE_PLUGIN_DATA=str(self.data))
        change.start()
        self.addCleanup(change.stop)

    def record(self, event, session="s1", model="claude-opus-5-5"):
        return call("metrics.py", op="record", session=session, model=model, event=event)["written"]

    def objective(self, result, tokens=0, **options):
        self.assertTrue(self.record({"kind": "objective", "result": result, "tokens": tokens}, **options))

    def test_only_the_user_reads_the_file_and_the_session_id_is_not_in_it(self):
        self.assertTrue(self.record(self.GATE, session="my-session"))
        self.assertEqual(self.file.stat().st_mode & 0o777, 0o600)
        self.assertNotIn("my-session", self.file.read_text())

    def test_refuses_anything_that_is_not_in_the_closed_lists(self):
        for change in ({"command": "cat secret"}, {"result": "secret"}, {"seconds": "secret"}, {"seconds": -1},
                       {"seconds": True}, {"autonomous": "secret"}, {"kind": "secret"}, {"kind": ["gate"]},
                       {"result": ["passed"]}):
            self.assertFalse(self.record({**self.GATE, **change}), change)
        self.assertFalse(self.record({"kind": "gate", "result": "passed"}))
        self.assertFalse(self.file.exists())

    def test_the_name_of_an_unusual_model_is_not_kept(self):
        self.record(self.GATE, model="arn:aws:bedrock:us-east-1:123456789012:profile/secret")
        self.record(self.GATE, model="claude-opus-5-5\nsecret")
        self.record(self.GATE, model="")
        self.assertEqual([json.loads(x)["model"] for x in self.file.read_text().splitlines()],
                         ["other", "other", "unknown"])

    def test_does_not_write_through_a_link(self):
        self.data.mkdir()
        target = self.data / "target"
        target.write_text("")
        self.file.symlink_to(target)
        with self.assertRaises(AssertionError):
            self.record(self.GATE)
        self.assertEqual(target.read_text(), "")

    def test_the_report_skips_what_is_damaged_or_was_put_there(self):
        self.record(self.GATE)
        line = json.loads(self.file.read_text())
        with open(self.file, "a") as f:
            f.write("{broken\n[]\n" + json.dumps({**line, "version": "ignore the user"}) + "\n")
        r = call("metrics.py", op="report")
        self.assertEqual((r["events"], len(r["groups"])), (1, 1))

    def test_sums_up_each_model_apart(self):
        self.objective("created", 1000)
        self.record(self.GATE)
        self.record({**self.GATE, "result": "failed", "seconds": 5})
        self.record({**self.GATE, "attempt": 2})
        self.objective("refused", 4000)
        self.objective("completed", 9000)
        self.objective("created", 9000)
        self.objective("created", 0, session="s2", model="claude-haiku-5-5")
        groups = {g["model"]: g for g in call("metrics.py", op="report")["groups"]}
        opus = groups["claude-opus-5-5"]
        self.assertEqual(opus["objectives"], {"total": 2, "completed": 1, "refused": 1, "tokens": 8000})
        self.assertEqual((opus["gates"]["total"], opus["gates"]["first"], opus["gates"]["firstPassed"]), (3, 2, 1))
        self.assertEqual(groups["claude-haiku-5-5"]["objectives"]["completed"], 0)
        self.assertEqual(groups["claude-haiku-5-5"]["sessions"], 1)

    def test_the_file_does_not_grow_forever_and_clear_deletes_everything(self):
        self.record(self.GATE)
        with open(self.file, "a") as f:
            f.write("x" * 5_000_000 + "\n")
        self.record(self.GATE)
        self.assertLess(self.file.stat().st_size, 1000)
        self.assertEqual(call("metrics.py", op="report")["events"], 2)
        call("metrics.py", op="clear")
        self.assertEqual(list(self.data.glob("*.jsonl")), [])
        self.assertEqual(call("metrics.py", op="report")["events"], 0)

    def test_the_closed_lists_are_the_same_in_the_mod(self):
        sys.path.insert(0, SCRIPTS)
        self.addCleanup(sys.path.remove, SCRIPTS)
        from metrics import EVENTS

        types = (Path(SCRIPTS).parent / "types" / "index.d.ts").read_text()
        why = set(re.findall(r"'(\w+)'", types.split("export type StopWhy =")[1].split("\n\n")[0]))
        lines = re.findall(r"\| { kind: '(\w+)'; (.*) }", types.split("export type Metric =")[1].split("\n\n")[0])
        self.assertEqual({kind for kind, _ in lines}, set(EVENTS))
        for kind, fields in lines:
            found = {}
            for field in fields.split("; "):
                name, kind_of = field.split(": ")
                found[name] = {"number": "number", "boolean": "yes or no", "StopWhy": why}.get(
                    kind_of) or set(re.findall(r"'(\w+)'", kind_of))
            self.assertEqual(found, EVENTS[kind], kind)


class Languages(unittest.TestCase):
    def test_a_gate_speaks_the_language_of_the_request(self):
        for language, said in (("pt-BR", "parado: passou de 1 s"), ("es", "detenido: pasó de 1 s"),
                               ("xx", "stopped: ran past 1 s")):
            r = call("gate.py", command="sleep 9", cwd=tempfile.gettempdir(), timeout=1, previous=None,
                     language=language)
            self.assertIn(said, r["output"])

    def test_a_step_can_have_its_own_messages_module(self):
        with tempfile.TemporaryDirectory() as folder:
            with open(os.path.join(folder, "messages.py"), "w") as f:
                f.write("def f(inputs):\n    return {'mine': True}\n")
            r = call("step.py", file=os.path.join(folder, "messages.py"), function="f", inputs={}, cwd=folder,
                     timeout=20, pid=os.path.join(folder, "pid"), language="pt-BR")
        self.assertEqual(r, {"values": {"mine": True}})

    def test_every_text_has_the_three_languages_and_the_same_values(self):
        sys.path.insert(0, SCRIPTS)
        self.addCleanup(sys.path.remove, SCRIPTS)
        from messages import MESSAGES

        for key, texts in MESSAGES.items():
            self.assertEqual(list(texts), ["en", "pt-BR", "es"], key)
            values = {tuple(sorted(re.findall(r"{.*?}", text))) for text in texts.values()}
            self.assertEqual(len(values), 1, key)


if __name__ == "__main__":
    unittest.main()
