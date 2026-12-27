"""python deploy/test_forma_start.py    on any system; nothing outside a temporary folder is touched"""

import os
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parent / "hooks"))
import forma_start


class Settings(unittest.TestCase):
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
        (self.folder / "forma.env").write_text("# of mine\nFORMA_BUILT=/a\nFORMA_COMMANDS=${FORMA_BUILT}/b\n", "utf-8")
        with mock.patch.dict(os.environ, FORMA_BUILT="/other"):
            found = forma_start.settings(self.folder)
        self.assertEqual((found["FORMA_BUILT"], found["FORMA_COMMANDS"]), ("/a", "/a/b"))
        self.assertEqual((found["FORMA_TOKEN"], found["FORMA_LISTEN"]), ("secret", "127.0.0.1:8771"))


if __name__ == "__main__":
    unittest.main()
