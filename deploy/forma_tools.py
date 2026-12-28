"""Tool choices shared by the build, project setup and server startup."""

import json
import os
import platform
import re
import shutil
import subprocess
import sys
from functools import cache
from pathlib import Path

EXE = ".exe" if os.name == "nt" else ""
RUST = "Rust 1.96 or newer from https://rustup.rs/"
LLVM = "LLVM 23.1 archive from https://github.com/llvm/llvm-project/releases/tag/llvmorg-23.1.7"
NEED = {
    "go": "Go 1.27.4 or newer from https://go.dev/dl/",
    "dotnet": ".NET 11 SDK from https://dotnet.microsoft.com/download/dotnet/11.0",
    "cmake": "CMake 3.28 or newer from https://cmake.org/download/",
    "ninja": "Ninja from https://ninja-build.org/",
    "cargo": RUST, "rustc": RUST,
}
MINIMUM = {"go": (1, 27, 4), "dotnet": (11,), "cargo": (1, 96), "rustc": (1, 96), "cmake": (3, 28)}
EXTENSIONS = {
    "cpp": "c cc cpp cxx h hh hpp inl", "rust": "rs", "csharp": "cs csproj", "go": "go",
    "lua": "lua", "python": "py", "shell": "sh bash", "powershell": "ps1 psm1", "batch": "bat cmd",
}


def windows():
    return os.name == "nt"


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
        yield Path(env.get("ProgramFiles", "C:/Program Files"))
        yield Path(env.get("LOCALAPPDATA", home / "AppData/Local")) / "Programs"
        yield home / "scoop/apps"
        yield Path(env.get("SystemDrive", "C:") + "/")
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


class Tools:
    def __init__(self, env, folders=()):
        self.env = env
        self.roots = list(roots(env))
        self.path = [Path(p) for p in env.get("PATH", "").split(os.pathsep) if p and Path(p).is_absolute()]
        self.folders = folders
        self.chosen = {}

    def bins(self, name):
        yield from self.path
        sub = {"cargo": ".cargo/bin", "rustc": ".cargo/bin", "go": "go/bin",
               "dotnet": "dotnet", "cmake": "CMake/bin"}.get(name)
        for base in self.roots:
            if sub:
                yield base / sub
            if name == "dotnet":
                yield base / ".dotnet"
                yield base / "share/dotnet"
            yield base / "bin"
        if windows() and name in ("cmake", "ninja"):
            for vs in self.visual_studio():
                yield vs / "Common7/IDE/CommonExtensions/Microsoft/CMake" / ("CMake/bin" if name == "cmake" else "Ninja")

    @cache
    def find(self, name):
        env = self.env
        own = env.get(name.upper())
        if name == "dotnet" and env.get("DOTNET_ROOT"):
            own = str(Path(env["DOTNET_ROOT"]) / ("dotnet" + EXE))
        if name == "go" and env.get("GOROOT"):
            own = str(Path(env["GOROOT"]) / "bin" / ("go" + EXE))
        paths = (d / (name + EXE) for d in self.bins(name))
        if own:
            paths = [Path(shutil.which(own, path=env.get("PATH", "")) or own)]
        best, chosen = (), None
        for path in dict.fromkeys(paths):
            if not path.is_file() or not os.access(path, os.X_OK):
                continue
            flag = {"go": "version", "dotnet": "--list-sdks"}.get(name, "--version")
            text = output([path, flag], env)
            if name == "dotnet":
                text = max((s for s in text.splitlines() if " [" in s), key=version, default="")
            found = version(text)
            if found >= MINIMUM.get(name, (0,)) and found > best:
                best, chosen = found, path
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
            v = version(header.read_text("utf-8"))
            return v if v[:2] == (23, 1) else ()

        own = self.env.get("LLVM_ROOT") or self.env.get("CMAKE_PREFIX_PATH")
        places = map(Path, own.split(os.pathsep)) if own else archives()
        best, chosen = (), None
        for place in dict.fromkeys(places):
            if (v := release(place)) > best:
                best, chosen = v, place
        if chosen:
            self.chosen["LLVM"] = str(chosen)
        return chosen

    @cache
    def visual_studio(self):
        folder = Path(self.env.get("ProgramFiles(x86)", "C:/Program Files (x86)"))
        vswhere = folder / "Microsoft Visual Studio/Installer/vswhere.exe"
        listed = output([vswhere, "-products", "*", "-all", "-property", "installationPath", "-utf8"], self.env)
        return [Path(p) for p in listed.splitlines() if p]

    def sdk(self):
        env = self.env
        kit = env.get("WindowsSdkDir")
        if not kit:
            import winreg
            try:
                with winreg.OpenKey(winreg.HKEY_LOCAL_MACHINE, r"SOFTWARE\Microsoft\Windows Kits\Installed Roots") as key:
                    kit = winreg.QueryValueEx(key, "KitsRoot10")[0]
            except OSError:
                return None
        arch = "arm64" if platform.machine().lower() in ("arm64", "aarch64") else "x64"
        versions = Path(kit, "Lib").glob(env.get("WindowsSDKVersion", "*").rstrip("\\/"))
        vc = [Path(env["VCToolsInstallDir"])] if env.get("VCToolsInstallDir") else [
            d for vs in self.visual_studio() for d in (vs / "VC/Tools/MSVC").glob("*")]
        tools = newest(d for d in vc if (d / "lib" / arch / "libcpmt.lib").is_file()
                       and (d / "include/vector").is_file())
        libs = newest(d for d in versions if (d / "um" / arch / "kernel32.lib").is_file()
                      and (d / "ucrt" / arch / "libucrt.lib").is_file()
                      and (Path(kit, "Include", d.name, "ucrt/stdlib.h")).is_file())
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
    extensions = {Path(p).suffix.lstrip(".") for p in os.fsdecode(listed.stdout).split("\0")}
    return {key for key, suffixes in EXTENSIONS.items() if extensions.intersection(suffixes.split())}


def projects(env):
    for path in Path(env["FORMA_PROJECTS"]).glob("*.json"):
        try:
            project = json.loads(path.read_bytes())
            if isinstance(project.get("built"), str) and isinstance(project.get("readers", {}), dict):
                yield path, project
        except (OSError, ValueError, AttributeError):
            pass  # The server reports malformed projects individually.
