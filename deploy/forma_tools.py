"""Tool choices shared by the build, project setup and server startup."""

import json
import os
import platform
import re
import shutil
import sys
import subprocess
from concurrent.futures import ThreadPoolExecutor
from functools import cache
from pathlib import Path

EXE = ".exe" if os.name == "nt" else ""
WINDOWS_SDK = ('MSVC and Windows SDK: winget install Microsoft.VisualStudio.2022.BuildTools '
               '--override "--wait --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended"')


def linux_install(path, apt, dnf, pacman):
    if shutil.which("dnf", path=path):
        return f"sudo dnf install {dnf}"
    if shutil.which("pacman", path=path):
        return f"sudo pacman -S {pacman}"
    return f"sudo apt install {apt}"


def remedies(system, machine, path=None):
    # The Windows LLVM installer lacks the static libraries. Use the full release archive.
    llvm = "https://github.com/llvm/llvm-project/releases"
    archive = ""
    if system == "win32":
        node = "winget install OpenJS.NodeJS.LTS"
        go, dotnet = "winget install GoLang.Go", "winget install Microsoft.DotNet.SDK.11"
        rust, cmake = "winget install Rustlang.Rustup", "winget install Kitware.CMake"
        target = "aarch64" if machine.lower() in ("arm64", "aarch64") else "x86_64"
        archive = f"clang%2Bllvm-23.1.7-{target}-pc-windows-msvc"
    elif system == "darwin":
        node = "brew install node"
        go, dotnet, rust, cmake = "brew install go", "brew install --cask dotnet-sdk", "brew install rust", "brew install cmake"
    else:
        node = linux_install(path, "nodejs", "nodejs", "nodejs")
        arch = {"x86_64": "amd64", "aarch64": "arm64"}.get(machine)
        go = f'curl -fsSL https://go.dev/dl/go1.27.5.linux-{arch}.tar.gz | tar -xzC "$HOME"' if arch else "https://go.dev/dl/"
        dotnet = "curl -fsSL https://dot.net/v1/dotnet-install.sh | bash -s -- --channel 11.0"
        rust = "curl -fsSL https://sh.rustup.rs | sh"
        cmake = linux_install(path, "cmake", "cmake", "cmake")
        if arch:
            archive = "LLVM-23.1.7-Linux-" + ("X64" if arch == "amd64" else "ARM64")
    get = (f'curl -fsSL {llvm}/download/llvmorg-23.1.7/{archive}.tar.xz | tar -xJC "$HOME"'
           if archive else "brew install llvm" if system == "darwin" else f"{llvm}/tag/llvmorg-23.1.7")
    return {
        "node": f"Node.js 18 or newer: {node}",
        "llvm": f"LLVM 23.1 archive: {get}", "go": f"Go 1.27.4 or newer: {go}", "dotnet": f".NET 11 SDK: {dotnet}",
        "cmake": f"CMake 3.28 or newer: {cmake}", "ninja": "Ninja: winget install Ninja-build.Ninja",
        "cargo": f"Rust 1.96 or newer: {rust}", "rustc": f"Rust 1.96 or newer: {rust}",
    }


NEED = remedies(sys.platform, platform.machine())
LLVM = NEED["llvm"]
MINIMUM = {"go": (1, 27, 4), "dotnet": (11,), "cargo": (1, 96), "rustc": (1, 96), "cmake": (3, 28), "node": (18,)}
EXTENSIONS = {
    "cpp": "c cc cpp cxx h hh hpp inl", "rust": "rs", "csharp": "cs csproj", "go": "go",
    "lua": "lua", "python": "py", "shell": "sh bash", "powershell": "ps1 psm1", "batch": "bat cmd",
    "typescript": "ts tsx mts cts js jsx mjs cjs svelte",
}


def windows():
    return os.name == "nt"


def missing_headers(compiler, env, cpp=False):
    language, header = ("c++", "vector") if cpp else ("c", "stdlib.h")
    if compiler:
        try:
            run = subprocess.run([compiler, "-x", language, "-fsyntax-only", "-"], env=env, capture_output=True,
                                 input=f"#include <{header}>\n".encode(), timeout=10)
            if run.returncode == 0:
                return ""
        except (OSError, subprocess.TimeoutExpired):
            pass
    command = linux_install(env["PATH"], "build-essential", "gcc-c++ glibc-devel", "base-devel")
    return f"{language.upper()} compiler and development headers: {command}"


def output(command, env):
    try:
        run = subprocess.run(command, capture_output=True, env=env, timeout=10,
                             creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
        if not run.returncode:
            return run.stdout.decode("utf-8", "replace")
    except (OSError, subprocess.TimeoutExpired):
        pass
    return ""


def roots(env):
    home = Path.home()
    yield from (home, home / ".local")
    if windows():
        yield Path(env.get("PROGRAMFILES", "C:/Program Files"))
        yield Path(env.get("LOCALAPPDATA", home / "AppData/Local")) / "Programs"
        yield home / "scoop/apps"
        yield Path(env.get("SYSTEMDRIVE", "C:") + "/")
    else:
        yield from map(Path, ("/usr", "/usr/lib", "/usr/local", "/usr/local/opt", "/opt", "/opt/homebrew", "/opt/homebrew/opt"))


def version(text):
    match = re.search(r"\d+(?:\.\d+)+", text)
    return tuple(map(int, match[0].split("."))) if match else ()


def databases(settings):
    for project in settings:
        cpp = project.get("readers", {}).get("cpp", {})
        if "commands" in cpp:
            yield Path(cpp["commands"])


def commands(folder):
    try:
        return json.loads((folder / "compile_commands.json").read_bytes())
    except (OSError, ValueError):
        return []


def compiler_roots(folders):
    # A database is data. Never execute a command line from it.
    for folder in folders:
        for entry in commands(folder):
            args = entry.get("arguments") or re.findall(r'"[^"]+"|\S+', entry.get("command", ""))
            if args:
                compiler = Path(args[0].strip('"'))
                if compiler.is_absolute():
                    yield compiler.parent.parent
                    break


@cache
def ignored(key):
    print(f"Forma: inherited {key} is unusable, looking elsewhere", file=sys.stderr)


class Tools:
    def __init__(self, env, folders=(), own=()):
        self.env = env
        self.own = set(own) | set(env.get("FORMA_OVERRIDES", "").split())
        self.roots = list(roots(env))
        self.path = [Path(p) for p in env.get("PATH", "").split(os.pathsep) if p and Path(p).is_absolute()]
        self.folders = folders
        self.chosen = {}

    def discard_inherited(self, key):
        """An installer may have left a choice behind. Only Forma's own files pin it."""
        if not self.env.get(key) or key in self.own:
            return False
        ignored(key)
        del self.env[key]
        return True

    def preference(self, *keys):
        given = (k for k in keys if self.env.get(k))
        return max(given, key=lambda k: k in self.own, default=None)

    @cache
    def check_compilers(self):
        for key in ("CC", "CXX"):
            command = self.env.get(key)
            if command and not any(shutil.which(c, path=self.env["PATH"]) for c in (command, command.split(" ")[0])):
                self.discard_inherited(key)
        file = self.env.get("CMAKE_TOOLCHAIN_FILE")
        if file and Path(file).is_absolute() and not Path(file).is_file():
            self.discard_inherited("CMAKE_TOOLCHAIN_FILE")

    def bins(self, name):
        yield from self.path
        sub = {"cargo": ".cargo/bin", "rustc": ".cargo/bin", "go": "go/bin",
               "dotnet": "dotnet", "cmake": "CMake/bin", "node": "nodejs"}.get(name)
        for base in self.roots:
            if sub:
                yield base / sub
            if name == "dotnet":
                yield base / ".dotnet"
                yield base / "share/dotnet"
            yield base / "bin"
        if name == "node":
            for key in ("NVM_SYMLINK", "VOLTA_HOME"):
                if self.env.get(key):
                    yield Path(self.env[key]) / ("bin" if key == "VOLTA_HOME" else "")
            for base in self.roots:
                yield from (base / ".nvm/versions/node").glob("*/bin")
        if windows() and name in ("cmake", "ninja"):
            for vs in self.visual_studio():
                yield vs / "Common7/IDE/CommonExtensions/Microsoft/CMake" / ("CMake/bin" if name == "cmake" else "Ninja")

    @cache
    def find(self, name):
        env = self.env
        root = {"go": "GOROOT", "dotnet": "DOTNET_ROOT"}.get(name)
        key = self.preference(root, name.upper())
        if key and key not in self.own and "PATH" in self.own:
            # A project can select Go by PATH alone. An inherited GOROOT
            # would even make that go command use the other installation.
            clean = {k: v for k, v in env.items() if k not in (root, name.upper())}
            if chosen := self.select(name, (d / (name + EXE) for d in self.path), clean):
                for k in env.keys() - clean.keys():
                    del env[k]
                return chosen
        paths = (d / (name + EXE) for d in self.bins(name))
        if key:
            own = env[key]
            if key == root:
                own = str(Path(own) / ("bin" if name == "go" else "") / (name + EXE))
            paths = [Path(shutil.which(own, path=env.get("PATH", "")) or own)]
        chosen = self.select(name, paths, env)
        if not chosen and key and self.discard_inherited(key):
            return self.find(name)
        return chosen

    def select(self, name, paths, env):
        best, chosen = (), None
        for path in dict.fromkeys(paths):
            if not path.is_file() or not os.access(path, os.X_OK):
                continue
            flag = {"go": "version", "dotnet": "--list-sdks"}.get(name, "--version")
            text = output([path, flag], env)
            if name == "dotnet":
                # A preview runtime won't load a reader targeting the stable framework.
                runtimes = output([path, "--list-runtimes"], env)
                stable = re.findall(r"^Microsoft\.NETCore\.App ([\d.]+) \[", runtimes, re.M)
                if not any(version(v) >= MINIMUM[name] for v in stable):
                    continue
                text = max(re.findall(r"^[\d.]+(?= \[)", text, re.M), key=version, default="")
            found = version(text)
            if found >= MINIMUM.get(name, (0,)) and found > best:
                best, chosen = found, path
                if "PATH" in self.own and path.parent in self.path:
                    break
        if chosen:
            self.chosen[name] = f"{chosen} ({'.'.join(map(str, best))})"
        return chosen

    @cache
    def archive(self):
        def archives():
            yield from compiler_roots(self.folders)
            for folder in self.path:
                yield folder.parent
                for name in ("clang", "llvm-config"):
                    exe = folder / (name + EXE)
                    if exe.is_file():
                        yield exe.resolve().parent.parent
            for base in self.roots:
                yield base
                for pattern in ("llvm*", "LLVM*", "clang+llvm*"):
                    yield from base.glob(pattern)
                    yield from (base / "Downloads").glob(pattern)

        def release(folder):
            header = folder / "include/clang/Basic/Version.inc"
            if not header.is_file() or not (folder / "include/clang/AST/ASTContext.h").is_file():
                return ()
            for lib in ("clangAST", "LLVMCore"):
                if not (folder / "lib" / (lib + ".lib" if windows() else "lib" + lib + ".a")).is_file():
                    return ()
            if windows() and not (folder / "bin/lld-link.exe").is_file():
                return ()
            for key, name in (("CC", "clang"), ("CXX", "clang++")):
                if not self.env.get(key) and not (folder / "bin" / ("clang-cl.exe" if windows() else name)).is_file():
                    return ()
            v = version(header.read_text("utf-8"))
            return v if v[:2] == (23, 1) else ()

        self.check_compilers()
        key = self.preference("LLVM_ROOT", "CMAKE_PREFIX_PATH")
        places = map(Path, self.env[key].split(os.pathsep)) if key else archives()
        best, chosen = (), None
        for place in dict.fromkeys(places):
            if (v := release(place)) > best:
                best, chosen = v, place
        if chosen:
            self.chosen["LLVM"] = str(chosen)
        elif key and self.discard_inherited(key):
            return self.archive()
        return chosen

    @cache
    def cpp_need(self):
        self.check_compilers()
        if self.env.get("CMAKE_TOOLCHAIN_FILE"):
            return ""
        if windows() and not self.sdk():
            return WINDOWS_SDK
        if sys.platform == "darwin" and not self.env.get("SDKROOT") and not output(["xcrun", "--show-sdk-path"], self.env):
            return "macOS SDK: xcode-select --install"
        if not (archive := self.archive()):
            return LLVM
        if sys.platform.startswith("linux"):
            return missing_headers(self.env.get("CXX", archive / "bin/clang++"), self.env, cpp=True)
        return ""

    @cache
    def visual_studio(self):
        folder = Path(self.env.get("PROGRAMFILES(X86)", "C:/Program Files (x86)"))
        vswhere = folder / "Microsoft Visual Studio/Installer/vswhere.exe"
        listed = output([vswhere, "-products", "*", "-all", "-property", "installationPath", "-utf8"], self.env)
        return [Path(p) for p in listed.splitlines() if p]

    def installed_kit(self):
        import winreg
        try:
            with winreg.OpenKey(winreg.HKEY_LOCAL_MACHINE, r"SOFTWARE\Microsoft\Windows Kits\Installed Roots") as key:
                return winreg.QueryValueEx(key, "KitsRoot10")[0]
        except OSError:
            return None

    def sdk(self):
        env = {k.upper(): v for k, v in self.env.items()}
        kit = env.get("WINDOWSSDKDIR") or self.installed_kit()
        if not kit:
            return None
        arch = "arm64" if platform.machine().lower() in ("arm64", "aarch64") else "x64"
        versions = Path(kit, "Lib").glob(env.get("WINDOWSSDKVERSION", "*").rstrip("\\/"))
        vc = [Path(env["VCTOOLSINSTALLDIR"])] if env.get("VCTOOLSINSTALLDIR") else [
            d for vs in self.visual_studio() for d in (vs / "VC/Tools/MSVC").glob("*")]
        tools = newest(d for d in vc if (d / "lib" / arch / "libcpmt.lib").is_file()
                       and (d / "include/vector").is_file())
        libs = newest(d for d in versions if (d / "um" / arch / "kernel32.lib").is_file()
                      and (d / "ucrt" / arch / "libucrt.lib").is_file()
                      and (Path(kit, "Include", d.name, "ucrt/stdlib.h")).is_file())
        if not tools and self.discard_inherited("VCTOOLSINSTALLDIR"):
            return self.sdk()
        if not libs:
            if not (Path(kit) / "Lib").is_dir() and self.discard_inherited("WINDOWSSDKDIR"):
                return self.sdk()
            if self.discard_inherited("WINDOWSSDKVERSION") or self.discard_inherited("WINDOWSSDKDIR"):
                return self.sdk()
        if not tools or not libs:
            return None
        include = Path(kit, "Include", libs.name)
        self.chosen.update(MSVC=str(tools), SDK=str(include))
        return {
            "INCLUDE": os.pathsep.join(map(str, [tools / "include", include / "ucrt", include / "shared", include / "um"])),
            "LIB": os.pathsep.join(map(str, [tools / "lib" / arch, libs / "ucrt" / arch, libs / "um" / arch])),
            "PATH": os.pathsep.join([str(tools / "bin" / ("Host" + arch) / arch),
                                    str(Path(kit, "bin", libs.name, arch)), env["PATH"]]),
        }


def newest(paths):
    return max(paths, key=lambda p: version(p.name), default=None)


def languages(root):
    listed = subprocess.run(["git", "-C", str(root), "ls-files", "-co", "--exclude-standard", "-z"], capture_output=True,
                            creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
    if listed.returncode:
        raise ValueError(f"{root} is no git tree")
    extensions = {Path(p).suffix.lstrip(".") for p in os.fsdecode(listed.stdout).split("\0")
                  if "node_modules" not in p.split("/")}
    return {key for key, suffixes in EXTENSIONS.items() if extensions.intersection(suffixes.split())}


def projects(env, *, include_disabled=False):
    for path in Path(env["FORMA_PROJECTS"]).glob("*.json"):
        try:
            project = json.loads(path.read_bytes())
            if isinstance(project.get("built"), str) and isinstance(project.get("readers", {}), dict):
                if include_disabled or not project.get("disabled"):
                    yield path, project
        except (OSError, ValueError, AttributeError):
            pass  # The server reports malformed projects individually.


def program(place, key):
    if key == "typescript":
        return place / "forma-typescript/forma-typescript.cjs"
    if key == "csharp":
        place = place / "forma-csharp"
    if key in ("batch", "powershell"):
        key = "shell"
    return place / ("forma-" + key + EXE)


def database(root):
    # Build directories are often ignored by git. Prefer the latest database for this tree. Another working tree or
    # repository inside it has its own, and there can be many of them.
    tree = root.resolve()
    found = []
    for folder, inside, files in os.walk(root):
        inside[:] = [name for name in inside if not os.path.lexists(os.path.join(folder, name, ".git"))]
        if "compile_commands.json" in files:
            found.append(Path(folder, "compile_commands.json"))
    for path in sorted(found, key=lambda p: p.stat().st_mtime_ns, reverse=True):
        files = (Path(c["file"]) for c in commands(path.parent) if c.get("file"))
        if any(file.is_absolute() and file.resolve().is_relative_to(tree) for file in files):
            return path.parent
    return root / "build"


def runtime(tools, keys):
    """The Go reader runs go, the Rust reader runs cargo, and the .NET host needs the SDK's root."""
    env = tools.env
    missing = {}
    for key, name in (("go", "go"), ("rust", "cargo"), ("rust", "rustc"), ("csharp", "dotnet"), ("typescript", "node")):
        if key not in keys:
            continue
        if binary := tools.find(name):
            if name == "node":
                env["NODE"] = str(binary)
                continue
            if binary.parent != Path(env["PATH"].split(os.pathsep, 1)[0]):
                env["PATH"] = str(binary.parent) + os.pathsep + env["PATH"]
            if name == "dotnet":
                env["DOTNET_ROOT"] = str(binary.resolve().parent)
        else:
            missing[key] = NEED[name]
    return env, missing


def defaults(keys, root, place, env, path):
    readers = {key: {"program": program(place, key).as_posix()} for key in sorted(keys)}
    if "cpp" in readers:
        readers["cpp"]["commands"] = database(root).as_posix()
    if "python" in readers:
        readers["python"]["arguments"] = ["--pyrefly", (place / ("pyrefly" + EXE)).as_posix()]
    if "csharp" in readers:
        readers["csharp"]["commands"] = (Path(env["FORMA_STORES"]) / path.stem / "csharp").as_posix()
    return readers


def main_tree(root):
    # Git lists the main tree first, even when asked in another working tree.
    if (root / ".git").is_file():
        listed = subprocess.check_output(["git", "-C", root, "worktree", "list", "--porcelain", "-z"],
                                         creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
        return Path(os.fsdecode(listed.split(b"\0", 1)[0].removeprefix(b"worktree "))).resolve()
    return root


def add(root, place, env, *, automatic=False, known=()):
    here = root.resolve()
    root = main_tree(here)
    folder = Path(env["FORMA_PROJECTS"])
    for path, project in projects(env, include_disabled=True):
        built = Path(project["built"]).resolve()
        if built in (root, here):
            if project.get("disabled"):
                if automatic:
                    return
                raise ValueError(f"remove disabled from {path} first")
            root = built
            break
        if automatic and any(root.is_relative_to(Path(d).resolve()) or here.is_relative_to(Path(d).resolve())
                             for d in [built, *project.get("folders", [])]):
            return
    else:
        path = folder / (root.name + ".json")
        number = 1
        while path.exists():
            number += 1
            path = folder / f"{root.name}-{number}.json"
        project = {"built": root.as_posix()}
    keys = languages(root)
    if root != here:
        keys.update(languages(here))
    if automatic and keys <= set(known):
        return
    readers = project.setdefault("readers", {})
    readers.update(defaults(keys.union(known) - readers.keys(), root, place, env, path))
    for key in sorted(keys):
        if automatic and key != "csharp":
            continue  # prepare checks the tools of these readers.
        reader = readers[key]
        own = reader.get("environment", {})
        tools = Tools(env | own, own=own)
        found, missing = runtime(tools, [key])
        if key == "csharp":
            dest = Path(reader.get("commands", Path(env["FORMA_STORES"]) / path.stem / "csharp"))
            binary = Path(reader["program"])
            if not automatic and binary == program(place, key) and program(place / "new", key).is_file():
                binary = program(place / "new", key)
            # MSBuild can give a command even before restore, without the project's references.
            if binary.is_file() and key not in missing and not commands(dest) and any(root.rglob("project.assets.json")):
                subprocess.run([binary, "commands", root, dest], cwd=root, env=found, stdout=sys.stderr if automatic else None,
                               creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0), check=False)
        if automatic:
            continue
        print(f"{key}: {reader['program']}", reader.get("commands", ""))
        for name, choice in tools.chosen.items():
            print(f"{name} = {choice}")
    if not path.exists():
        folder.mkdir(parents=True, exist_ok=True)
        with path.open("x", encoding="utf-8") as file:
            file.write(json.dumps(project, indent=2) + "\n")
    if not automatic:
        print(f"project: {path}")
    return path, project


def reader_environment(env, key, own):
    original = env | own
    tools = Tools(original.copy(), own=own)
    found, missing = runtime(tools, [key])
    changes = {k: v for k, v in found.items() if original.get(k) != v or (key == "typescript" and k == "NODE")}
    # A reader inherits the server's environment. Replace rejected settings there too.
    for k in original.keys() - found.keys():
        binary = tools.find(k.lower()) if k in ("CARGO", "RUSTC") else None
        changes[k] = str(binary) if binary else ""
    return changes, missing.get(key)


def prepare(env, added=None):
    """Run the distinct compiler checks alongside Git so the first session can get its advice."""
    with ThreadPoolExecutor(max_workers=4) as pool:
        return inspect_projects(env, pool, added)


def inspect_projects(env, pool, added):
    settings = [added] if added else list(projects(env))
    tools = Tools(env.copy(), databases(project for _, project in settings))

    @cache
    def check(key, values):
        return pool.submit(reader_environment, env, key, dict(values))

    reports, environments, checks, extra = {}, {}, {}, {}
    for path, project in settings:
        missing = reports[path.stem] = {}
        readers = project.get("readers", {})
        if added:
            extra[path.stem] = readers
        elif not EXTENSIONS.keys() <= readers.keys():
            root = Path(project["built"])
            try:
                more = languages(root) - readers.keys()
                if more:
                    extra[path.stem] = defaults(more, root, Path(__file__).parent, env, path)
                    readers = readers | extra[path.stem]
            except (OSError, ValueError):
                pass  # A project that can't be opened is reported by the server.
        for key, reader in readers.items():
            if not isinstance(reader, dict) or not isinstance(reader.get("program"), str):
                continue
            own = reader.get("environment", {})
            if not isinstance(own, dict) or not all(isinstance(v, str) for v in own.values()):
                continue
            if key in ("go", "rust", "csharp", "typescript"):
                checks[path.stem, key] = check(key, tuple(sorted(own.items())))
            binary = Path(reader["program"])
            if not binary.is_file():
                need = tools.cpp_need() if key == "cpp" else ""
                missing[key] = need or f"{binary.name}: sh deploy/build.sh"
            elif key in ("cpp", "csharp") and isinstance(reader.get("commands"), str):
                folder = Path(reader["commands"])
                if key == "cpp" and not (folder / "compile_commands.json").is_file():
                    missing[key] = "compile_commands.json: configure with -DCMAKE_EXPORT_COMPILE_COMMANDS=ON"
                if key == "csharp" and not commands(folder):
                    missing[key] = "restored projects. Run dotnet restore and start a session."
            elif key == "python":
                args = reader.get("arguments", [])
                if not isinstance(args, list) or not all(isinstance(a, str) for a in args):
                    continue
                if "--pyrefly" not in args[:-1] or not Path(args[args.index("--pyrefly") + 1]).is_file():
                    missing[key] = "Pyrefly: sh deploy/build.sh"
    for (project, key), pending in checks.items():
        changes, unavailable = pending.result()
        if unavailable:
            reports[project][key] = unavailable
        elif changes:
            environments.setdefault(project, {})[key] = changes
    return {"missing": {k: v for k, v in reports.items() if v}, "environment": environments, "extra": extra}


def discover(env, folder, known):
    added = add(folder, Path(__file__).parent, env, automatic=True, known=known)
    if added:
        return {"file": str(added[0]), **prepare(env, added)}


if __name__ == "__main__":
    env = dict(os.environ)
    report = discover(env, Path(sys.argv[1]), sys.argv[2:]) if sys.argv[1:] else prepare(env)
    json.dump(report, sys.stdout)
