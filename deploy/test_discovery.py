"""Discovery sees only the trial installation and the versions supplied by the test."""

import contextlib
import io
import json
import os
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

sys.dont_write_bytecode = True
import build
import forma_tools as tools


class Discovery(unittest.TestCase):
    def setUp(self):
        home = tempfile.TemporaryDirectory()
        self.addCleanup(home.cleanup)
        self.home = Path(home.name) / "café Δ"
        self.home.mkdir()
        self.root = self.home / "a tree"
        self.root.mkdir()
        self.place = self.home / ".forma"
        self.projects = self.place / "projects"
        self.env = {"PATH": str(self.home / "bin"), "FORMA_PROJECTS": str(self.projects)}
        self.enterContext(mock.patch.dict(os.environ, self.env, clear=True))
        self.enterContext(mock.patch.object(tools, "roots", return_value=[self.home]))
        self.enterContext(mock.patch.object(tools, "output", side_effect=self.output))
        self.enterContext(mock.patch.object(tools, "windows", return_value=False))
        self.versions = {}

    def file(self, path, text=""):
        path.parent.mkdir(exist_ok=True, parents=True)
        path.write_text(text, encoding="utf-8")
        path.chmod(0o755)
        return path

    def tool(self, name, version, where="bin"):
        program = self.file(self.home / where / (name + tools.EXE))
        self.versions[program] = version
        return program

    def output(self, command, *args, **kwargs):
        return self.versions.get(Path(command[0]), "")

    def test_newest_usable_unless_named(self):
        self.tool("go", "go version go1.9.2")
        go = self.tool("go", "go version go1.27.5", "go/bin")
        self.assertEqual(tools.Tools(self.env).find("go"), go)
        other = self.tool("go", "go version go1.27.4", "other/bin")
        self.assertEqual(tools.Tools(self.env | {"GOROOT": str(other.parent.parent)}).find("go"), other)
        self.tool("dotnet", "11.0.1", "bin")
        self.assertIsNone(tools.Tools(self.env).find("dotnet"), "a runtime alone has no SDK")
        sdk = self.tool("dotnet", "11.0.101 [sdk]", "dotnet")
        self.assertEqual(tools.Tools(self.env).find("dotnet"), sdk)
        self.tool("cargo", "cargo 1.95.0")
        self.assertIsNone(tools.Tools(self.env).find("cargo"))

    def test_only_an_archive_with_the_headers_and_libraries_fits(self):
        def archive(name, version):
            folder = self.home / name
            self.file(folder / "include/clang/Basic/Version.inc", f"#define CLANG_VERSION {version}\n")
            self.file(folder / "include/clang/AST/ASTContext.h")
            for lib in ("clangAST", "LLVMCore"):
                self.file(folder / "lib" / f"lib{lib}.a")
            return folder

        old = archive("llvm-23.1.2", "23.1.2")
        newest = archive("LLVM-23.1.10", "23.1.10")
        archive("llvm-24", "24.1.0")
        (archive("llvm-23.1.11", "23.1.11") / "lib/libclangAST.a").unlink()
        self.assertEqual(tools.Tools(self.env).archive(), newest)
        self.assertEqual(tools.Tools(self.env | {"CMAKE_PREFIX_PATH": str(old)}).archive(), old)
        own = archive("outside/toolchain", "23.1.12")
        self.file(self.root / "out/compile_commands.json", json.dumps([
            {"file": str(self.root / "main.cpp"), "arguments": [str(own / "bin/clang++"), "-c", "main.cpp"]}
        ]))
        self.assertEqual(tools.Tools(self.env, [self.root / "out"]).archive(), own)

    def test_a_windows_sdk_needs_matching_headers_and_libraries(self):
        kit, vc = self.home / "kit", self.home / "vc"
        self.file(vc / "lib/x64/libcpmt.lib")
        self.file(vc / "include/vector")
        self.file(kit / "Lib/10.9/um/x64/kernel32.lib")
        self.file(kit / "Lib/10.9/ucrt/x64/libucrt.lib")
        self.file(kit / "Include/10.10/ucrt/stdlib.h")
        env = self.env | {"WindowsSdkDir": str(kit), "VCToolsInstallDir": str(vc)}
        with mock.patch("platform.machine", return_value="x86_64"):
            tools_here = tools.Tools(env)
            self.assertIsNone(tools_here.sdk())
            self.file(kit / "Include/10.9/ucrt/stdlib.h")
            self.assertIn("10.9", tools_here.sdk()["INCLUDE"])

    def test_missing_is_a_failure_only_where_needed(self):
        self.enterContext(mock.patch.object(build, "languages", return_value=set()))
        self.enterContext(mock.patch.object(build, "compilers", return_value=tools.NEED))
        self.enterContext(mock.patch.object(build, "configure", return_value=([], "")))
        for key in ("go", "cpp", "csharp"):
            name = "forma-" + key
            piece = next(one for one in build.PIECES if one[0] == name)
            made = piece[3]
            project = self.projects / "one.json"
            for needs in ("none", "project", "waiting", "installed"):
                with self.subTest(key=key, needs=needs):
                    readers = {key: {"program": str(made)}} if needs == "project" else {}
                    self.file(project, json.dumps({"built": str(self.root), "readers": readers}))
                    folder = self.place / (key + needs)
                    if needs == "installed":
                        self.file(folder / made.name)
                    if needs == "waiting":
                        self.file(folder / "new" / made.name, "old")
                    with mock.patch.object(build, "PIECES", [piece]), mock.patch("sys.argv", ["", str(folder)]):
                        with contextlib.redirect_stdout(io.StringIO()) as said, contextlib.redirect_stderr(said):
                            self.assertEqual(build.main(), int(needs != "none"))
                    self.assertIn("https://", said.getvalue())
                    if needs == "waiting":
                        self.assertEqual((folder / "new" / made.name).read_text(), "old")


if __name__ == "__main__":
    unittest.main()
