"""Tests the REPL, the gates and the steps with real processes: python3 tests/test_scripts.py"""
import json
import os
import signal
import subprocess
import sys
import tempfile
import time
import unittest
import uuid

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


if __name__ == "__main__":
    unittest.main()
