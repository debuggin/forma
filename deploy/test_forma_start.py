"""python deploy/test_forma_start.py    on any system; nothing outside a temporary folder is touched"""

import contextlib
import http.server
import io
import json
import os
import subprocess
import sys
import tempfile
import threading
import time
import unittest
import venv
from pathlib import Path
from unittest import mock

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parent / "hooks"))
sys.path.insert(0, str(Path(__file__).resolve().parent))
import agents
import build
import forma_start


class Settings(unittest.TestCase):
    def choose_python(self, python, **extra):
        # Put the fixed Unix installation folders inside the same trial as PATH.
        script = Path(__file__).with_name("python.sh").read_text("utf-8")
        script = script.replace("/usr/local/bin", "./local/bin").replace("/opt/homebrew/bin", "./brew/bin")
        env = dict(os.environ, PYTHON=python.as_posix(), OS="Windows_NT", **extra)
        isolate = 'PATH=./bin HOME=. LOCALAPPDATA=. PROGRAMFILES=.\n'
        return subprocess.run(["sh", "-c", isolate + script], cwd=self.folder, env=env, capture_output=True)

    def test_an_unusable_inherited_python_does_not_hide_a_working_one(self):
        python = self.folder / "bin/python3"
        python.parent.mkdir()
        python.write_text("#!/bin/sh\necho 51000000\n", "utf-8")
        python.chmod(0o755)
        run = self.choose_python(self.folder / "gone")
        self.assertEqual(run.returncode, 0, run.stderr)
        self.assertIn(b"PYTHON", run.stderr)

    def test_windowsapps_can_hold_python_or_the_store_redirector(self):
        python = self.folder / "WindowsApps" / "python"
        python.parent.mkdir()
        python.write_text('#!/bin/sh\necho ran >> "$MARK"\necho 51000000\n', "utf-8")
        python.chmod(0o755)
        marker = self.folder / "ran"
        readlink = self.folder / "bin/readlink"
        readlink.parent.mkdir()
        readlink.write_text('#!/bin/sh\necho "/Program Files/WindowsApps/$TARGET"\n', "utf-8")
        readlink.chmod(0o755)
        for target, works in (("AppInstallerPythonRedirector.exe", False), ("python3.13.exe", True)):
            with self.subTest(target=target):
                run = self.choose_python(python, MARK=marker.as_posix(), TARGET=target)
                self.assertEqual(marker.exists(), works)
                self.assertEqual(run.returncode == 0, works, run.stderr)

    def test_an_absent_or_old_python_has_an_install_command(self):
        for present in (False, True):
            with self.subTest(present=present):
                python = self.folder / "python3.10"
                if present:
                    python.write_text("#!/bin/sh\nexit 1\n", "utf-8")
                    python.chmod(0o755)
                run = self.choose_python(python)
                self.assertNotEqual(run.returncode, 0)
                self.assertIn(b"winget install", run.stderr)

    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.folder = Path(folder.name)
        (self.folder / "token.txt").write_text("secret\n", "utf-8")

    def path(self, **programs):
        """A PATH of folders with these programs in them."""
        for name, files in programs.items():
            (self.folder / name).mkdir()
            for file in files:
                (self.folder / name / file).write_text("", "utf-8")
        return os.pathsep.join(str(self.folder / name) for name in programs)

    def test_the_linker_of_a_unix_shell_is_not_in_the_path_of_the_readers(self):
        path = self.path(shell=["link.exe", "ls.exe"], tools=["cargo.exe"], compiler=["link.exe", "cl.exe"])
        with mock.patch.dict(os.environ, PATH=path):
            found = forma_start.settings(self.folder)["PATH"]
        self.assertEqual([Path(one).name for one in found.split(os.pathsep)], ["tools", "compiler"])

    def test_the_file_goes_before_the_environment(self):
        (self.folder / "forma.env").write_text("# of mine\nFORMA_PROJECTS=/a\nFORMA_STORES=${FORMA_PROJECTS}/b\n", "utf-8")
        with mock.patch.dict(os.environ, FORMA_PROJECTS="/other"):
            found = forma_start.settings(self.folder)
        self.assertEqual((found["FORMA_PROJECTS"], found["FORMA_STORES"]), ("/a", "/a/b"))
        self.assertEqual((found["FORMA_TOKEN"], found["FORMA_LISTEN"]), ("secret", "127.0.0.1:8771"))


@contextlib.contextmanager
def serving(server, stop=None):
    """Stop serving before the socket closes, even when the hook or an assertion fails."""
    with server:
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            yield f"127.0.0.1:{server.server_port}"
        finally:
            if stop is not None:
                stop.set()
            server.shutdown()
            thread.join()


class Hook(unittest.TestCase):
    def test_the_session_can_start_the_server_while_discovery_is_still_running(self):
        with tempfile.TemporaryDirectory() as folder:
            home = Path(folder)
            program = home / ("forma.exe" if forma_start.WINDOWS else "forma")
            program.touch()
            (home / "forma_tools.py").write_text("raise AssertionError('synchronous discovery')", "utf-8")
            probe, server = mock.Mock(), mock.Mock(pid=42)
            server.poll.return_value = None
            with mock.patch.object(forma_start, "settings", return_value={"FORMA_LISTEN": "localhost", "FORMA_TOKEN": ""}), \
                 mock.patch.object(forma_start, "answers", side_effect=[False, False, True]), \
                 mock.patch.object(forma_start, "tell_folder", return_value=""), mock.patch.object(forma_start, "running", return_value=None), \
                 mock.patch("sys.argv", ["hook", str(program), folder, "session"]), \
                 mock.patch("subprocess.Popen", side_effect=[probe, server]) as launch:
                self.assertEqual(forma_start.main(), 0)
            discovery, serving = launch.call_args_list
            self.assertNotIn("FORMA_TOKEN", discovery.kwargs["env"])
            self.assertIs(serving.kwargs["stdin"], probe.stdout)
            probe.wait.assert_not_called()

    def test_compiler_probes_receive_no_server_credential(self):
        with tempfile.TemporaryDirectory() as folder:
            home = Path(folder)
            (home / "forma_tools.py").touch()
            program = home / "forma"
            program.touch()

            def probe(args, **options):
                self.assertEqual(args[1], home / "forma_tools.py")
                self.assertNotIn("FORMA_TOKEN", options["env"])
                raise ValueError("probed")

            with mock.patch("subprocess.Popen", side_effect=probe), self.assertRaisesRegex(ValueError, "probed"):
                forma_start.start(program, home, {"FORMA_TOKEN": ""}, "")

    def test_session_shows_the_reply_once_even_for_antigravity(self):
        line = "Go needs Go from https://go.dev/dl/"
        with mock.patch.object(forma_start, "settings", return_value={"FORMA_LISTEN": "localhost", "FORMA_TOKEN": ""}):
            with mock.patch.object(forma_start, "answers", return_value=True), mock.patch.object(
                forma_start, "tell_folder", return_value=line
            ):
                self.assertEqual(self.said(), line + "\n")
                step = json.loads(self.said("antigravity"))["injectSteps"]
                self.assertEqual(step, [{"systemMessage": {"systemMessage": line}}])

    def test_the_only_agent_gets_the_interpreter_that_worked(self):
        server = agents.Server.__new__(agents.Server)
        server.name, server.url, server.token, server.reading, server.earlier = "forma", "", "", "", []
        server.wanted = json.loads(Path(__file__).with_name("hooks.json").read_text("utf-8"))
        with tempfile.TemporaryDirectory() as folder, mock.patch("sys.stdout", new_callable=io.StringIO):
            home = Path(folder)
            python = (home / "café Δ" / "python3.13").as_posix()
            env = {"FORMA_CREDENTIALS": folder, "FORMA_PROGRAM": "program"}
            with mock.patch.dict(os.environ, env, clear=True), mock.patch("sys.executable", python):
                with mock.patch.object(agents, "HOME", home), mock.patch("shutil.which", lambda s: s if s == "agy" else None):
                    server.folder = Path(__file__).parent
                    self.assertEqual([a.name for a in agents.agents(server, "")], ["Antigravity"])
                    hooks = server.hooks("Antigravity", "forma", home)
                    self.assertTrue(hooks["SessionStart"][0]["command"].startswith(f'"{python}" '))

    def said(self, *words):
        with tempfile.TemporaryDirectory() as folder, mock.patch("sys.stdout", new_callable=io.StringIO) as out:
            with mock.patch("sys.argv", ["forma_start.py", f"{folder}/forma", folder, "session", *words]):
                self.assertEqual(forma_start.main(), 0)
        return out.getvalue()

    def test_a_failure_is_a_line_and_for_antigravity_the_same_line_as_json(self):
        self.assertRegex(self.said(), "^The code search forma is not there: .*token.txt")
        step = json.loads(self.said("antigravity"))["injectSteps"][0]["systemMessage"]["systemMessage"]
        self.assertRegex(step, "^The code search forma is not there: .*token.txt")

    def test_the_server_is_told_the_folder_and_the_hook_says_nothing(self):
        told = []

        class Server(http.server.BaseHTTPRequestHandler):
            def do_GET(self):
                self.send_error(401)

            def do_POST(self):
                body = self.rfile.read(int(self.headers["Content-Length"])).decode()
                told.append((self.path, self.headers["Authorization"], body))
                self.send_response(202)
                self.end_headers()

            def log_message(self, *_):
                pass

        with serving(http.server.HTTPServer(("127.0.0.1", 0), Server)) as address, tempfile.TemporaryDirectory() as folder:
            (Path(folder) / "token.txt").write_text("secret", "utf-8")
            words = ["forma_start.py", f"{folder}/forma", folder]
            listen = {"FORMA_LISTEN": address}
            with mock.patch.dict(os.environ, listen), mock.patch("sys.stdout", new_callable=io.StringIO) as out:
                for more in (["session"], []):
                    with mock.patch("sys.argv", words + more):
                        self.assertEqual(forma_start.main(), 0)
        self.assertEqual((told, out.getvalue()), ([("/update", "Bearer secret", os.getcwd())], ""))

    def against(self, get, post):
        """What the hook says when a server answers so, None for never, and how long it takes."""
        stop = threading.Event()

        class Server(http.server.BaseHTTPRequestHandler):
            def do_GET(self):
                stop.wait() if get is None else self.send_error(get)

            def do_POST(self):
                # Closing with an unread request can reset the connection before Windows sees the reply.
                self.rfile.read(int(self.headers["Content-Length"]))
                stop.wait() if post is None else self.send_error(post)

            def log_message(self, *_):
                pass

        server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Server)
        with serving(server, stop) as address, tempfile.TemporaryDirectory() as folder:
            (Path(folder) / "token.txt").write_text("secret", "utf-8")
            listen = mock.patch.dict(os.environ, FORMA_LISTEN=address)
            words = mock.patch("sys.argv", ["forma_start.py", f"{folder}/forma", folder, "session"])
            ours = mock.patch.object(forma_start, "running", lambda *_: 1)
            with listen, words, ours, mock.patch("sys.stdout", new_callable=io.StringIO) as out:
                begun = time.monotonic()
                self.assertEqual(forma_start.main(), 0)
                took = time.monotonic() - begun
        return out.getvalue(), took

    def test_a_server_that_never_answers_holds_up_no_session(self):
        with mock.patch.object(forma_start, "PATIENCE_OF_SESSION", 1):
            said, took = self.against(None, None)
        self.assertRegex(said, "^The code search forma is not there: it runs, but gives no answer")
        self.assertLess(took, 5)
        self.assertEqual(self.against(401, None)[0], "", "it is told the folder and busy")

    def test_a_refusal_is_said(self):
        self.assertIn("it refuses the token in token.txt", self.against(401, 401)[0])
        self.assertIn("with 500", self.against(401, 500)[0])

    def test_a_folder_that_is_gone_is_not_told(self):
        # On Windows Path.resolve() itself can ask for the working directory during startup.
        with mock.patch("os.getcwd", side_effect=FileNotFoundError), mock.patch("urllib.request.urlopen") as send:
            self.assertIsNone(forma_start.tell_folder("http://127.0.0.1/mcp", "secret"))
            send.assert_not_called()

    def test_codex_runs_the_replacement_hook_with_the_chosen_python(self):
        folder = Path(self.enterContext(tempfile.TemporaryDirectory(prefix="hook trial "))).resolve()
        token = folder / "token.txt"
        token.write_text("trial-token", "utf-8")
        server = agents.Server(Path(__file__).parent, "forma", "", token, token, "", "")
        hooks = agents.Hooks(lambda name: server.hooks("Codex", name, folder))
        file = folder / "hooks.json"
        other = {"hooks": [{"type": "command", "command": 'cmd.exe /d /c call "python" "other.py"'}]}
        old = '"old folder/python" "old folder/hooks/forma_start.py" "old program" "old folder" session'
        earlier = {"hooks": [{"type": "command", "command": old, "timeout": 60}]}
        drive = {"hooks": [{"type": "command", "command": "C:" + old}]}
        self.assertEqual(hooks.sign(drive), hooks.sign(earlier))
        file.write_text(json.dumps({"hooks": {"SessionStart": [other, earlier]}}), "utf-8")

        # Report what the shell actually started, without starting a server or an agent.
        script = folder / "hooks/forma_start.py"
        script.parent.mkdir()
        script.write_text("import json, sys\nprint(json.dumps([sys.executable, *sys.argv[1:]]))", "utf-8")
        venv.create(folder / "chosen python", with_pip=False)
        python = folder / "chosen python" / ("Scripts/python.exe" if os.name == "nt" else "bin/python")
        program = (folder / "my program").as_posix()
        self.enterContext(mock.patch.dict(os.environ, FORMA_PROGRAM=program, FORMA_CREDENTIALS=folder.as_posix()))
        self.enterContext(mock.patch("sys.executable", str(python)))
        self.enterContext(mock.patch("sys.stdout", new_callable=io.StringIO))
        self.assertTrue(agents.change("put", file, hooks, server, ""))
        self.assertFalse(agents.change("put", file, hooks, server, ""))
        kept, installed = json.loads(file.read_text("utf-8"))["hooks"]["SessionStart"]
        self.assertEqual(kept, other)
        command = installed["hooks"][0]["command"]
        if os.name == "nt":
            shells = [["pwsh", "-NoProfile", "-Command", command], f'cmd.exe /c "{command}"']
        else:
            shells = [["/bin/sh", "-c", command]]
        for shell in shells:
            with self.subTest(shell=shell):
                run = subprocess.run(shell, cwd=folder, input=b"{}", capture_output=True)
                self.assertEqual(run.returncode, 0, run.stderr)
                executable, *args = json.loads(run.stdout)
                self.assertEqual(Path(executable), python)
                self.assertEqual(args, [program, folder.as_posix(), "session"])
        self.assertTrue(agents.change("out", file, hooks, server, ""))
        self.assertEqual(json.loads(file.read_text("utf-8")), {"hooks": {"SessionStart": [other]}})


class Build(unittest.TestCase):
    def test_reader_versions(self):
        versions = build.versions()
        for name, *_ in build.PIECES:
            if name.startswith("forma-"):
                with self.subTest(reader=name):
                    self.assertEqual(build.sources(name), versions[name][0], "check the facts and update readers/versions")

    def test_changed_reader_does_not_claim_its_old_facts(self):
        with tempfile.TemporaryDirectory() as place, mock.patch.object(sys, "stderr", new_callable=io.StringIO) as said:
            folder = Path(place)
            (folder / "forma-cpp").write_bytes(b"reader")
            versions = build.versions()
            with mock.patch.object(build, "CLONE", folder), mock.patch.object(build, "versions", return_value=versions):
                source = folder / "readers/cpp/facts.cpp"
                source.parent.mkdir(parents=True)
                source.write_bytes(b"changed")
                build.stamp(folder, "forma-cpp")
                version = (folder / "forma-cpp.facts").read_text().split()[1]
                self.assertEqual(version, build.sources("forma-cpp"))
                source.write_bytes(b"changed again")
                self.assertNotEqual(version, build.sources("forma-cpp"))
            self.assertIn("forma-cpp", said.getvalue())
            self.assertNotEqual(version, versions["forma-cpp"][1])

    def setUp(self):
        self.enterContext(mock.patch.dict(os.environ, {"PATH": ""}, clear=True))
        self.enterContext(mock.patch("forma_tools.roots", return_value=[]))
        self.enterContext(mock.patch.object(build, "configure", return_value=([], "")))
        self.enterContext(mock.patch.object(build.Tools, "find", return_value="compiler"))
        self.compilers = self.enterContext(mock.patch.object(build, "compilers", return_value={}))

    def test_nothing_is_built_when_an_installed_reader_would_be_left_behind(self):
        with tempfile.TemporaryDirectory() as folder, mock.patch("sys.stderr", new_callable=io.StringIO) as said:
            (Path(folder) / f"forma-go{build.EXE}").write_text("", "utf-8")
            self.compilers.return_value = {"go": "no compiler"}
            with mock.patch("sys.argv", ["build.py", folder]), mock.patch("subprocess.run") as run:
                self.assertEqual(build.main(), 1)
            self.assertEqual((run.call_count, (Path(folder) / "new").exists()), (0, False))
            self.assertIn("forma-go: needs no compiler", said.getvalue())

    def test_what_is_built_is_there_as_a_whole_or_not_at_all(self):
        with tempfile.TemporaryDirectory() as folder, mock.patch("sys.stdout", new_callable=io.StringIO) as said:
            place = Path(folder)
            made = [place / "made" / name for name in ("one", "two")]
            (place / "made").mkdir()
            seen = []

            def run(command, **_):
                # Somebody calls run.sh while this build is under way.
                (place / "run" / "token.txt").write_text("secret", "utf-8")
                words = ["forma_start.py", str(place / "run" / "forma"), str(place / "run")]
                with mock.patch("sys.argv", words), mock.patch.object(forma_start, "answers", lambda _: True):
                    with mock.patch.object(forma_start, "replace") as replace:
                        self.assertEqual(forma_start.main(), 0)
                seen.append(replace.called)
                made[int(command[1])].write_text(command[1], "utf-8")
                return mock.Mock(returncode=0 if command[2] == "good" else 1)

            for second, there in (("bad", False), ("good", True)):
                seen.clear()
                pieces = [
                    ("one", "python", [["python", "0", "good"]], made[0]),
                    ("two", "python", [["python", "1", second]], made[1]),
                ]
                with mock.patch.object(build, "PIECES", pieces), mock.patch("subprocess.run", run):
                    with mock.patch("sys.argv", ["", f"{folder}/run"]):
                        self.assertEqual(build.main(), 0 if there else 1)
                self.assertEqual((seen, (place / "run" / "new").exists()), ([False, False], there))
            self.assertEqual(sorted(one.name for one in (place / "run" / "new").iterdir()), ["forma_tools.py", "one", "two"])
            # One that this build does not make stays, and is never seen without the others.
            (place / "run" / "new" / "three").write_text("3", "utf-8")
            moves = []
            rename = Path.rename

            def moved(one, to):
                new = place / "run" / "new"
                moves.append(sorted(there.name for there in new.iterdir()) if new.exists() else None)
                return rename(one, to)

            with mock.patch.object(build, "PIECES", pieces), mock.patch("subprocess.run", run):
                with mock.patch("sys.argv", ["", f"{folder}/run"]):
                    with mock.patch.object(Path, "rename", moved):
                        self.assertEqual(build.main(), 0)
            self.assertEqual(moves, [["forma_tools.py", "one", "three", "two"], None, None])
            self.assertEqual(sorted(one.name for one in (place / "run" / "new").iterdir()), ["forma_tools.py", "one", "three", "two"])
            self.assertIn("nothing will be installed", said.getvalue())


if __name__ == "__main__":
    unittest.main()
