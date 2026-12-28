"""Project setup in real Git working trees. No compilers or readers are needed."""

import json
import os
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest import mock

import forma_tools as tools


class Projects(unittest.TestCase):
    def setUp(self):
        trial = tempfile.TemporaryDirectory()
        self.addCleanup(trial.cleanup)
        self.home = Path(trial.name).resolve()
        self.place = self.home / ".forma"
        self.folder = self.place / "projects"
        self.env = dict(os.environ, FORMA_PROJECTS=str(self.folder), FORMA_STORES=str(self.place / "stores"))
        self.enterContext(mock.patch("tempfile.gettempdir", return_value=str(self.home / "tmp")))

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

    def test_temporary_and_text_only_trees_stay_out(self):
        self.assertIsNone(self.add(self.tree("tmp/one")))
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
