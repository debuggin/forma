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
        self.env = {"PATH": str(self.home / "bin"), "FORMA_PROJECTS": str(self.projects),
                    "FORMA_STORES": str(self.place / "stores")}
        self.enterContext(mock.patch.dict(os.environ, self.env, clear=True))
        self.enterContext(mock.patch.object(tools, "roots", return_value=[self.home]))
        self.enterContext(mock.patch.object(tools, "output", side_effect=self.output))
        self.enterContext(mock.patch.object(tools, "windows", return_value=False))
        self.enterContext(mock.patch("sys.platform", "linux"))
        self.enterContext(contextlib.redirect_stdout(io.StringIO()))
        self.versions = {}
        tools.ignored.cache_clear()

    def test_typescript_and_javascript_share_node_and_its_advice(self):
        self.file(tools.program(self.place, "typescript"))
        self.file(self.projects / "shop.json", json.dumps({
            "built": str(self.root), "readers": {
                "typescript": {"program": str(tools.program(self.place, "typescript"))},
            },
        }))
        for suffix in "ts tsx mts cts js jsx mjs cjs svelte".split():
            with mock.patch("subprocess.run", return_value=mock.Mock(returncode=0, stdout=f"a.{suffix}\0".encode())):
                self.assertEqual(tools.languages(self.root), {"typescript"})
        with mock.patch.object(tools, "languages", return_value={"typescript"}):
            self.assertIn("Node.js", tools.prepare(self.env)["missing"]["shop"]["typescript"])
            node = self.tool("node", "v24.12.0", "nodejs")
            report = tools.prepare(self.env)
            self.assertFalse(report["missing"])
            self.assertEqual(report["environment"]["shop"]["typescript"]["NODE"], str(node))

    def test_a_departed_compiler_does_not_hide_the_one_on_path(self):
        for name, version in (("cargo", "1.96.0"), ("rustc", "1.99.0"), ("cmake", "3.30.0")):
            compiler = self.tool(name, version)
            env = self.env | {name.upper(): str(self.home / "gone")}
            with contextlib.redirect_stderr(io.StringIO()) as said:
                self.assertEqual(tools.Tools(env).find(name), compiler)
            self.assertIn(name.upper(), said.getvalue())
            self.assertNotIn(name.upper(), env)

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
        if command[1] == "--list-runtimes":
            return self.runtime
        return self.versions.get(Path(command[0]), "")

    runtime = "Microsoft.NETCore.App 11.0.1 [runtime]"

    def test_dotnet_must_run_the_reader(self):
        self.tool("dotnet", "11.0.100-rc.3.26522.148 [sdk]")
        self.assertIsNone(tools.Tools(self.env).find("dotnet"))
        self.tool("dotnet", "11.0.101 [sdk]")
        self.runtime = "Microsoft.NETCore.App 10.0.14 [runtime]\nMicrosoft.NETCore.App 11.0.0-rc.3 [runtime]"
        self.assertIsNone(tools.Tools(self.env).find("dotnet"))

    def test_inherited_roots_are_tried_but_cannot_hide_working_tools(self):
        preview = self.tool("dotnet", "11.0.100-rc.3 [sdk]", "preview")
        stable = self.tool("dotnet", "11.0.101 [sdk]")
        go = self.tool("go", "go version go1.27.5", "go/bin")
        inherited = self.env | {"DOTNET_ROOT": str(preview.parent), "GOROOT": str(self.home / "gone")}
        with contextlib.redirect_stderr(io.StringIO()) as said:
            env, missing = tools.runtime(tools.Tools(inherited), ["csharp", "go"])
        self.assertEqual(missing, {})
        self.assertEqual(env["DOTNET_ROOT"], str(stable.resolve().parent))
        self.assertNotIn("GOROOT", env)
        self.assertIn(str(go.parent), env["PATH"])
        self.assertEqual(len(said.getvalue().splitlines()), 2)
        for name in ("DOTNET_ROOT", "GOROOT"):
            self.assertIn(name, said.getvalue())

    def test_an_explicit_root_is_not_replaced(self):
        self.tool("dotnet", "11.0.101 [sdk]")
        gone = str(self.home / "gone")
        self.file(self.place / "forma.env", f"DOTNET_ROOT={gone}\n")
        self.assertIsNone(tools.Tools(build.environment(self.place)).find("dotnet"))
        reader = {"program": str(self.file(tools.program(self.place, "csharp"))), "environment": {"DOTNET_ROOT": gone}}
        self.file(self.projects / "one.json", json.dumps({"built": str(self.root), "readers": {"csharp": reader}}))
        with mock.patch.object(tools, "languages", return_value={"csharp"}), mock.patch("subprocess.run") as run:
            tools.add(self.root, self.place, self.env)
            run.assert_not_called()
            self.assertIn(".NET 11 SDK", tools.prepare(self.env)["missing"]["one"]["csharp"])

    def test_commands_for_the_host(self):
        win = tools.remedies("win32", "AMD64")
        linux = tools.remedies("linux", "x86_64", self.env["PATH"])
        mac = tools.remedies("darwin", "arm64")
        self.assertIn("winget install", win["go"])
        self.assertIn("Microsoft.DotNet.SDK.11", win["dotnet"])
        self.assertIn("windows-msvc.tar.xz", win["llvm"])
        self.assertIn("go1.27.5.linux-amd64.tar.gz", linux["go"])
        self.assertIn("--channel 11.0", linux["dotnet"])
        self.assertIn("LLVM-23.1.7-Linux-X64.tar.xz", linux["llvm"])
        self.assertIn("brew install", mac["go"])
        for command in [*win.values(), *linux.values(), *mac.values()]:
            self.assertEqual(len(command.splitlines()), 1)

    def test_cmake_and_headers_use_the_same_package_manager(self):
        self.enterContext(mock.patch.object(build, "windows", return_value=False))
        for manager, install, headers in (("apt", "apt install", "build-essential"),
                                          ("dnf", "dnf install", "gcc-c++ glibc-devel"),
                                          ("pacman", "pacman -S", "base-devel")):
            with self.subTest(manager=manager), mock.patch("shutil.which", side_effect=lambda name, path: name == manager):
                missing = build.compilers(tools.Tools(self.env), self.env)
                self.assertIn(f"sudo {install} cmake", missing["cmake"])
                self.assertIn(f"sudo {install} {headers}", missing["cargo"])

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
            for compiler in ("clang", "clang++"):
                self.file(folder / "bin" / compiler)
            self.file(folder / "include/clang/Basic/Version.inc", f"#define CLANG_VERSION {version}\n")
            self.file(folder / "include/clang/AST/ASTContext.h")
            for lib in ("clangAST", "LLVMCore"):
                self.file(folder / "lib" / f"lib{lib}.a")
            return folder

        old = archive("llvm-23.1.2", "23.1.2")
        newest = archive("LLVM-23.1.10", "23.1.10")
        archive("llvm-24", "24.1.0")
        (archive("llvm-23.1.11", "23.1.11") / "lib/libclangAST.a").unlink()
        (archive("llvm-23.1.12", "23.1.12") / "bin/clang++").unlink()
        self.assertEqual(tools.Tools(self.env).archive(), newest)
        self.assertEqual(tools.Tools(self.env | {"CMAKE_PREFIX_PATH": str(old)}).archive(), old)
        with contextlib.redirect_stderr(io.StringIO()) as said:
            env = self.env | {"CMAKE_PREFIX_PATH": str(self.home / "gone"), "CXX": str(self.home / "gone"),
                              "CMAKE_TOOLCHAIN_FILE": str(self.home / "gone")}
            self.assertEqual(tools.Tools(env).archive(), newest)
            for key in ("CXX", "CMAKE_TOOLCHAIN_FILE", "CMAKE_PREFIX_PATH"):
                self.assertIn(key, said.getvalue())
        own = archive("outside/toolchain", "23.1.13")
        self.file(self.root / "out/compile_commands.json", json.dumps([
            {"file": str(self.root / "main.cpp"), "arguments": [str(own / "bin/clang++"), "-c", "main.cpp"]}
        ]))
        self.assertEqual(tools.Tools(self.env, [self.root / "out"]).archive(), own)

    def test_a_windows_sdk_needs_matching_headers_and_libraries(self):
        self.enterContext(mock.patch.object(tools.Tools, "visual_studio", return_value=[]))
        self.enterContext(mock.patch.object(tools.Tools, "installed_kit", return_value=None))
        kit, vc = self.home / "kit", self.home / "vc"
        self.file(vc / "lib/x64/libcpmt.lib")
        self.file(vc / "include/vector")
        self.file(kit / "Lib/10.9/um/x64/kernel32.lib")
        self.file(kit / "Lib/10.9/ucrt/x64/libucrt.lib")
        self.file(kit / "Include/10.10/ucrt/stdlib.h")
        env = self.env | {"WindowsSdkDir": str(kit), "VCToolsInstallDir": str(vc)}
        with mock.patch("platform.machine", return_value="x86_64"):
            tools_here = tools.Tools(env, own=env)
            self.assertIsNone(tools_here.sdk())
            self.file(kit / "Include/10.9/ucrt/stdlib.h")
            self.assertIn("10.9", tools_here.sdk()["INCLUDE"])
            copied = {k.upper(): v for k, v in env.items()}
            self.assertIn("10.9", tools.Tools(copied).sdk()["INCLUDE"])
            with contextlib.redirect_stderr(io.StringIO()) as said:
                copied["WINDOWSSDKVERSION"] = "10.8"
                self.assertIn("10.9", tools.Tools(copied).sdk()["INCLUDE"])
                self.assertIn("WINDOWSSDKVERSION", said.getvalue())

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
                    self.assertIn(tools.NEED[piece[1]], said.getvalue())
                    if needs == "waiting":
                        self.assertEqual((folder / "new" / made.name).read_text(), "old")


    def test_llvm_can_go_after_the_reader_was_linked(self):
        binary = self.file(tools.program(self.place, "cpp"))
        self.file(self.root / "compile_commands.json", "[]")
        reader = {"program": str(binary), "commands": str(self.root)}
        self.file(self.projects / "one.json", json.dumps({"built": str(self.root), "readers": {"cpp": reader}}))
        with mock.patch.object(tools, "languages", return_value={"cpp"}), mock.patch.object(
            tools.Tools, "cpp_need", return_value=tools.LLVM
        ) as probe:
            self.assertEqual(tools.prepare(self.env)["missing"], {})
            probe.assert_not_called()

    def test_the_missing_headers_are_named_in_the_session_too(self):
        reader = {"program": str(tools.program(self.place, "cpp"))}
        self.file(self.projects / "one.json", json.dumps({"built": str(self.root), "readers": {"cpp": reader}}))
        with mock.patch.object(tools, "languages", return_value={"cpp"}):
            with mock.patch.object(tools.Tools, "archive", return_value=self.home), mock.patch("shutil.which", return_value=None):
                with mock.patch("subprocess.run", return_value=mock.Mock(returncode=1)):
                    missing = tools.prepare(self.env)["missing"]
                    self.assertIn("sudo apt install build-essential", missing["one"]["cpp"])
                    self.file(Path(reader["program"]))
                    missing = tools.prepare(self.env)["missing"]
                    self.assertEqual(missing, {})

    def test_missing_runtime_tools_are_reported_only_for_the_project_using_them(self):
        readers = {k: {"program": str(tools.program(self.place, k))} for k in ("go", "cpp", "csharp", "rust")}
        self.file(self.projects / "one.json", json.dumps({"built": str(self.root), "readers": readers}))
        self.file(self.projects / "two.json", json.dumps({"built": str(self.home), "readers": {}}))
        with mock.patch.object(tools, "languages", return_value=set()):
            reported = tools.prepare(self.env)["missing"]
        self.assertEqual(list(reported), ["one"])
        self.assertEqual(set(reported["one"]), set(readers))
        for key, need in (("cpp", "llvm"), ("go", "go"), ("rust", "cargo"), ("csharp", "dotnet")):
            self.assertEqual(reported["one"][key], tools.NEED[need])

    def test_start_checks_identical_reader_environments_once(self):
        go = self.tool("go", "go version go1.27.5")
        reader = {"program": str(self.file(tools.program(self.place, "go"))), "environment": {"PATH": str(go.parent)}}
        for name in ("one", "two"):
            self.file(self.projects / f"{name}.json", json.dumps({"built": str(self.root), "readers": {"go": reader}}))
        with mock.patch.object(tools, "languages", return_value={"go"}):
            self.assertEqual(tools.prepare(self.env)["missing"], {})
        self.assertEqual(tools.output.call_count, 1)

    def test_the_projects_path_keeps_its_working_go_ahead_of_a_newer_installation(self):
        chosen = self.tool("go", "go version go1.27.4", "project/bin")
        self.tool("go", "go version go1.27.5", "go/bin")
        own = {"PATH": str(chosen.parent)}
        changes, missing = tools.reader_environment(self.env, "go", own)
        self.assertIsNone(missing)
        self.assertEqual((own | changes)["PATH"], own["PATH"])
        inherited = self.env | {"GOROOT": str(self.home / "go")}
        changes, missing = tools.reader_environment(inherited, "go", own)
        self.assertIsNone(missing)
        self.assertEqual((own | changes)["PATH"], own["PATH"])
        self.assertFalse((inherited | changes).get("GOROOT"))

    def test_start_does_not_list_files_if_all_languages_have_readers(self):
        readers = {key: {"program": str(self.file(tools.program(self.place, key)))} for key in tools.EXTENSIONS}
        self.file(self.projects / "one.json", json.dumps({"built": str(self.root), "readers": readers}))
        with mock.patch.object(tools, "languages", return_value=set()) as listed:
            tools.prepare(self.env)
        listed.assert_not_called()

    def test_database_knows_the_tree_by_either_name(self):
        other = self.root / ".." / self.root.name
        for root, source in [(self.root, other), (other, self.root)]:
            self.file(self.root / "out/compile_commands.json", json.dumps([{"file": str(source / "a.cpp")}]))
            self.assertEqual(tools.database(root), root / "out")

    def test_a_working_tree_inside_has_a_database_of_its_own(self):
        other = self.root / "worktrees/other"
        for root, age in [(self.root, 60), (other, 0)]:
            database = self.file(root / "out/compile_commands.json", json.dumps([{"file": str(root / "a.cpp")}]))
            os.utime(database, (1000 - age, 1000 - age))
        self.file(other / ".git", "gitdir: elsewhere")
        self.assertEqual(tools.database(self.root), self.root / "out")
        self.assertEqual(tools.database(other), other / "out")

    def test_add_finds_the_build_and_preserves_explicit_settings(self):
        self.tool("go", "go version go1.27.4", "go/bin")
        self.tool("dotnet", "11.0.101 [sdk]", "dotnet")
        self.file(self.place / "forma-csharp" / ("forma-csharp" + tools.EXE))
        self.file(self.root / "obj/project.assets.json", "{}")
        self.file(self.root / "out/compile_commands.json", json.dumps([{"file": str(self.root / "a.cpp")}]))
        languages = {"cpp", "go", "csharp", "python", "lua"}
        with mock.patch.object(tools, "languages", return_value=languages), mock.patch("subprocess.run") as run:
            tools.add(self.root, self.place, self.env)
            project, = self.projects.glob("*.json")
            settings = json.loads(project.read_text("utf-8"))
            readers = settings["readers"]
            self.assertEqual(set(readers), languages)
            self.assertEqual(Path(readers["cpp"]["commands"]), self.root.resolve() / "out")
            self.assertIn("commands", run.call_args.args[0])
            self.assertEqual(readers["python"]["arguments"][0], "--pyrefly")
            readers["go"]["environment"] = {"PATH": "own"}
            self.file(project, json.dumps(settings))
            tools.add(self.root / ".." / self.root.name, self.place, self.env)
            self.assertEqual(json.loads(project.read_text("utf-8"))["readers"]["go"], readers["go"])
            self.assertEqual(len(list(self.projects.glob("*.json"))), 1)

    def test_a_project_with_no_reader_language(self):
        with mock.patch.object(tools, "languages", return_value=set()):
            tools.add(self.root, self.place, self.env)
        project, = self.projects.glob("*.json")
        self.assertEqual(json.loads(project.read_text("utf-8"))["readers"], {})

    def test_a_new_language_in_a_known_project_leaves_its_file_alone(self):
        reader = {"program": str(self.file(self.home / "own")), "arguments": ["a", "b"]}
        path = self.file(self.projects / "shop.json", json.dumps({"built": str(self.root), "readers": {"lua": reader}}))
        before = path.read_bytes()
        with mock.patch.object(tools, "languages", return_value={"lua", "python"}):
            report = tools.prepare(self.env)
            self.assertNotIn("run.sh add", str(report))
            self.assertEqual(set(report["extra"]["shop"]), {"python"})
            tools.add(self.root, self.place, self.env)
        self.assertEqual(path.read_bytes(), before)

    def test_no_commands_before_restore(self):
        self.tool("dotnet", "11.0.101 [sdk]")
        reader = {"program": str(self.file(tools.program(self.place, "csharp"))), "commands": str(self.home)}
        self.file(self.home / "compile_commands.json", "[]")
        self.file(self.projects / "shop.json", json.dumps({"built": str(self.root), "readers": {"csharp": reader}}))
        with mock.patch.object(tools, "languages", return_value={"csharp"}):
            self.assertIn("restore", str(tools.prepare(self.env)["missing"]))
            with mock.patch("subprocess.run") as run:
                tools.add(self.root, self.place, self.env)
                run.assert_not_called()


if __name__ == "__main__":
    unittest.main()
