"""Project setup in real Git working trees. Set FORMA_TEST_PROGRAM to a built server beside its readers for MCP."""

import json
import os
import secrets
import socket
import subprocess
import sys
import tempfile
import time
import unittest
import urllib.request
from pathlib import Path

import forma_tools as tools
from hooks import forma_start


class Projects(unittest.TestCase):
    def setUp(self):
        trial = tempfile.TemporaryDirectory()
        self.addCleanup(trial.cleanup)
        self.home = Path(trial.name).resolve()
        self.place = self.home / ".forma"
        self.folder = self.place / "projects"
        self.env = dict(os.environ, FORMA_PROJECTS=str(self.folder), FORMA_STORES=str(self.place / "stores"))

    def tree(self, name, file="fare.lua"):
        root = self.home / name
        root.mkdir(parents=True)
        self.git(root, "init", "-q")
        (root / file).touch()
        return root

    def git(self, root, *args):
        subprocess.run(["git", "-C", root, *args], check=True, capture_output=True)

    def add(self, root):
        return tools.add(root, self.place, self.env, automatic=True)

    @unittest.skipUnless(os.environ.get("FORMA_TEST_PROGRAM"), "needs the server and the TypeScript reader")
    def test_a_session_or_a_search_sets_up_typescript(self):
        program = Path(os.environ["FORMA_TEST_PROGRAM"]).resolve()
        self.place.mkdir()
        with socket.socket() as port:
            port.bind(("127.0.0.1", 0))
            listen = f"127.0.0.1:{port.getsockname()[1]}"
        url = "http://" + listen
        token = secrets.token_hex()
        (self.place / "token.txt").write_text(token)
        env = self.env | {"FORMA_LISTEN": listen}
        hook = [sys.executable, forma_start.__file__, program, self.place]
        self.addCleanup(forma_start.stop, program, self.place, url + "/mcp")
        subprocess.run(hook, env=env, check=True)

        def ask(root, command=None):
            headers = {"Authorization": "Bearer " + token, "Content-Type": "application/json",
                       "Accept": "application/json, text/event-stream"}
            if command:
                name, args = "searches", {"path": str(root), "commands": [command]}
            else:
                name, args = "grep", {"path": [str(root)], "pattern": "function fare"}
            request = {"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                       "params": {"name": name, "arguments": args}}
            call = urllib.request.Request(url + "/mcp", json.dumps(request).encode(), headers)
            with urllib.request.urlopen(call, timeout=5) as reply:
                return json.load(reply)["result"]["content"][0]["text"]

        for first in ("session", "search", "read", "pipe"):
            with self.subTest(first=first):
                root = self.tree(first, "fare.ts")
                (root / "fare.ts").write_text("function fare() { return 2 }\nfunction sell() { return fare() }\n")
                if first == "session":
                    session = subprocess.run([*hook, "session"], cwd=root, env=env, check=True, capture_output=True)
                    self.assertEqual(session.stdout, b"")
                else:
                    commands = {"read": "sed -n 1p fare.ts", "pipe": "rg -n fare fare.ts | head -1"}
                    self.assertIn("1:function fare", ask(root, commands.get(first)))
                # A second search could set up the project itself. Wait for the first request to finish the reading.
                end = time.monotonic() + 20
                while True:
                    log = (self.place / "forma.log").read_text("utf-8")
                    if f"{root} is up to date" in log:
                        break
                    self.assertLess(time.monotonic(), end, log)
                    time.sleep(0.05)
                project = json.loads((self.folder / f"{first}.json").read_bytes())
                reader = project["readers"]["typescript"]
                self.assertEqual(Path(reader["program"]), tools.program(program.parent, "typescript"))
                answer = ask(root)
                self.assertIn("called by 1", answer)
                self.assertIn("fare.ts:2-2 fare.sell @2", answer)

    def test_a_worktree_names_the_main_tree_but_can_have_its_own_language(self):
        main = self.tree("café Δ")
        other = self.home / "other"
        self.git(main, "add", ".")
        self.git(main, "-c", "user.name=test", "-c", "user.email=test@example.invalid", "commit", "-qm", "one")
        self.git(main, "worktree", "add", "--detach", str(other))
        (other / "fare.py").touch()
        self.add(other)
        self.add(main)
        path, = self.folder.glob("*.json")
        project = json.loads(path.read_bytes())
        self.assertEqual(Path(project["built"]), main)
        self.assertEqual(set(project["readers"]), {"lua", "python"})

    def test_text_only_trees_stay_out(self):
        self.assertIsNone(self.add(self.tree("two", "note.md")))
        self.assertFalse(list(self.folder.glob("*.json")))

    def test_a_disabled_project_and_its_folders_stay_out(self):
        root, scripts = self.tree("one"), self.tree("scripts/sub")
        self.folder.mkdir(parents=True)
        file = self.folder / "mine.json"
        settings = {"built": str(root), "folders": [str(scripts.parent)], "readers": {}}
        file.write_text(json.dumps(settings))
        self.assertIsNone(self.add(scripts))
        settings["disabled"] = True
        file.write_text(json.dumps(settings))
        before = file.read_bytes()
        self.assertIsNone(self.add(root))
        self.assertEqual(file.read_bytes(), before)
        self.assertEqual(list(self.folder.glob("*.json")), [file])

    def test_two_repositories_can_have_the_same_name(self):
        roots = {self.tree("one/shop"), self.tree("two/shop")}
        for root in roots:
            self.add(root)
        self.assertEqual({Path(project["built"]) for _, project in tools.projects(self.env)}, roots)


if __name__ == "__main__":
    unittest.main()
