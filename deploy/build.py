"""Builds the server and every reader whose compiler is on this machine.

  python build.py FOLDER

FOLDER is where the programs run from, apart from the clone, because Windows does not replace a program that runs. What is
built goes into FOLDER/building, which becomes FOLDER/new once all is in it. run.sh installs it.
"""

import hashlib
import os
import platform
import shutil
import subprocess
import sys
import tomllib
from pathlib import Path

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parent / "hooks"))
from forma_start import environment
from forma_tools import EXE, LLVM, NEED, WINDOWS_SDK, Tools, databases, languages, missing_headers, output, projects, remedies, windows

CLONE = Path(__file__).resolve().parent.parent
MADE = CLONE / "target" / "deploy"
# Each program, its compiler, the commands and where they leave it (a folder counts whole).
PYREFLY = "pyrefly"
WITH_CARGO = ["forma", "forma-lua", "forma-names", "forma-python", "forma-rust", "forma-shell"]
CARGO = ["cargo", "build", "--release", "--locked", "--target-dir", str(MADE)]
PIECES = [
    *(
        (name, "cargo", [[*CARGO, "-p", name]], MADE / "release" / (name + EXE))
        for name in WITH_CARGO
    ),
    (
        "forma-typescript",
        "node",
        [[sys.executable, "readers/typescript/install.py", str(MADE / "forma-typescript")]],
        MADE / "forma-typescript",
    ),
    (
        "forma-go",
        "go",
        [["go", "-C", "readers/go", "build", "-trimpath", "-o", str(MADE / ("forma-go" + EXE)), "."]],
        MADE / ("forma-go" + EXE),
    ),
    (
        "forma-csharp",
        "dotnet",
        [
            [
                *("dotnet", "build", "readers/csharp/forma-csharp.csproj", "-c", "Release", "-nologo", "-v", "q"),
                *("--disable-build-servers", "-o", str(MADE / "forma-csharp")),
                f"-p:BaseIntermediateOutputPath={(MADE / 'csharp').as_posix()}/",
            ]
        ],
        MADE / "forma-csharp",
    ),
    (
        "forma-cpp",
        "cmake",
        [
            ["cmake", "--fresh", "-S", "readers/cpp", "-B", str(MADE / "cpp"), "-DCMAKE_BUILD_TYPE=Release"],
            ["cmake", "--build", str(MADE / "cpp"), "--config", "Release"],
        ],
        MADE / "cpp" / ("forma-cpp" + EXE),
    ),
    (
        # What the reader of Python asks. As its makers build it, one process takes over 6 GB and a quarter of an hour.
        PYREFLY,
        "cargo",
        [
            [
                *("cargo", "install", "--locked", "--git", "https://github.com/facebook/pyrefly", "--tag", "1.5.3"),
                *("--config", "profile.release.lto=false", "--config", "profile.release.codegen-units=16"),
                *("--target-dir", str(MADE / "pyrefly"), "--root", str(MADE), "--force", "pyrefly"),
            ]
        ],
        MADE / "bin" / (PYREFLY + EXE),
    ),
]


def configure(tools, env):
    """The compiler and SDK used by the archive must agree, even in a developer prompt."""
    if env.get("CMAKE_TOOLCHAIN_FILE"):
        return [], ""
    archive = tools.archive()
    if not archive:
        return [], LLVM
    flags = [f"-DLLVM_FOLDER={archive.as_posix()}"]
    if windows():
        env.setdefault("CMAKE_GENERATOR", "Ninja")
        if env["CMAKE_GENERATOR"] == "Ninja":
            if not (ninja := tools.find("ninja")):
                return [], NEED["ninja"]
            flags.append(f"-DCMAKE_MAKE_PROGRAM={ninja.as_posix()}")
        flags.append(f"-DCMAKE_LINKER={archive.as_posix()}/bin/lld-link.exe")
    for key, compiler in (("CC", "clang"), ("CXX", "clang++")):
        path = archive / "bin" / ("clang-cl.exe" if windows() else compiler)
        tools.chosen[key] = env.setdefault(key, str(path))
    if sys.platform.startswith("linux") and (why := missing_headers(env["CXX"], env, cpp=True)):
        return [], why
    return flags, ""


def compilers(tools, env):
    """Locate each tool once. A missing optional compiler affects only its own build."""
    missing = {}
    need = remedies(sys.platform, platform.machine(), env["PATH"])
    for name in ("cargo", "rustc", "go", "dotnet", "cmake", "node"):
        if not tools.find(name):
            missing[name] = need[name]
    if "rustc" in missing:
        missing["cargo"] = NEED["rustc"]
    elif "cargo" not in missing:
        env["PATH"] = os.pathsep.join([str(tools.find(n).parent) for n in ("cargo", "rustc")] + [env["PATH"]])
    if windows():
        if sdk := tools.sdk():
            env.update(sdk)
        else:
            missing["cargo"] = missing["cmake"] = WINDOWS_SDK
    elif sys.platform == "darwin":
        if not (sdk := output(["xcrun", "--show-sdk-path"], env).strip()):
            missing["cargo"] = missing["cmake"] = "macOS SDK: xcode-select --install"
        else:
            tools.chosen["SDK"] = env.setdefault("SDKROOT", sdk)
    else:
        cc = env.get("CC") or tools.find("cc") or tools.find("gcc") or tools.find("clang")
        if cc:
            env.setdefault("CC", str(cc))
        if why := missing_headers(cc, env):
            missing["cargo"] = why
    return missing


def sources(name):
    """What was built, including shared code and the locked dependencies of this reader."""
    folders = [CLONE / "readers" / name.removeprefix("forma-")]
    digest = hashlib.sha256()
    if name in WITH_CARGO:
        packages = tomllib.loads((CLONE / "Cargo.lock").read_text("utf-8"))["package"]
        needed = {name}
        while more := {dep.split()[0] for p in packages if p["name"] in needed
                       for dep in p.get("dependencies", [])} - needed:
            needed.update(more)
        for p in packages:
            if p["name"] not in needed:
                continue
            digest.update(str(p).encode())
            if "source" not in p and p["name"] != name:
                local = {"tree-sitter-lua": "grammars/lua", "forma-postgres": "parsers/postgres"}
                folders.append(CLONE / local.get(p["name"], "readers/" + p["name"].removeprefix("forma-")))
    for folder in folders:
        for path in sorted(folder.rglob("*"), key=Path.as_posix):
            if {"cases", "tests", "bin", "obj", "__pycache__"}.intersection(path.relative_to(folder).parts):
                continue
            if not path.is_file() or path.name.endswith((".md", "_test.go", "test.cjs")):
                continue
            digest.update(path.relative_to(CLONE).as_posix().encode() + b"\0")
            digest.update(hashlib.sha256(path.read_bytes().replace(b"\r\n", b"\n")).digest())
    return digest.hexdigest()


def versions():
    return {name: (source, version) for name, source, version in
            (line.split() for line in (CLONE / "readers/versions").read_text().splitlines())}


def stamp(folder, name):
    """Bind this build to the version of the facts it reports. See readers/README.md."""
    if not name.startswith("forma-"):
        return
    source = sources(name)
    approved, version = versions().get(name, (None, None))
    if source != approved:
        print(f"{name}: sources changed, using {source} until readers/versions is updated", file=sys.stderr)
        version = source
    if (folder / name).is_dir():
        folder /= name
    target = folder / (name + ".facts")
    parts = sorted(p for p in folder.iterdir()
                   if p != target and p.is_file() and (p.name == name or p.name.startswith(name + ".")))
    content = "".join(hashlib.sha256(p.read_bytes()).hexdigest() for p in parts)
    target.write_text(content + " " + version, encoding="ascii")


def main():
    folder = Path(sys.argv[1]).resolve()
    new = folder / "new"
    env = environment(Path(os.environ.get("FORMA_CREDENTIALS", folder)))
    settings = [project for _, project in projects(env)]
    needed = {"forma"}
    for project in settings:
        keys = set(project.get("readers", {}))
        if Path(project["built"]).is_dir():
            keys.update(languages(project["built"]))
        needed.update("forma-" + key for key in keys)
    tools = Tools(env, databases(settings))
    tools.check_compilers()
    cc = env.get("CC")
    missing = compilers(tools, env)
    cpp = env.copy()
    if not cc:
        # The system C compiler found for Cargo need not match the LLVM archive.
        cpp.pop("CC", None)
    flags, why = configure(tools, cpp)
    if why:
        missing.setdefault("cmake", why)
    for name, choice in tools.chosen.items():
        print(f"build: {name} = {choice}", flush=True)
    required = False
    for name, compiler, _, made in PIECES:
        if compiler in missing and (name == "forma" or compiler != "cargo"):
            print(f"{name}: needs {missing[compiler]}", file=sys.stderr)
            required |= name in needed or any((place / made.name).exists() for place in (folder, new))
    if required:
        print("build: nothing was built", file=sys.stderr)
        return 1
    # run.sh can be called at any time, and takes whatever is called new.
    building = folder / "building"
    shutil.rmtree(building, ignore_errors=True)
    building.mkdir(parents=True)
    said, failed = [], False
    for name, compiler, commands, made in PIECES:
        if compiler in missing:
            continue
        if name == PYREFLY and any((place / made.name).is_file() for place in (folder, new)):
            said.append(f"{name}: there already")
            continue
        print(f"build: {name}", flush=True)
        # Found by its whole path, so that a program in this folder is not taken for it.
        def failed_step(command):
            args = command if command[0] == sys.executable else [tools.find(compiler), *command[1:]]
            if "--fresh" in command:
                args.extend(flags)
            return subprocess.run(args, cwd=CLONE, env=cpp if compiler == "cmake" else env, check=False).returncode

        if any(map(failed_step, commands)) or not made.exists():
            said.append(f"{name}: FAILED, what {compiler} said stands above")
            failed = True
            continue
        if made.is_dir():
            shutil.copytree(made, building / made.name)
        else:
            shutil.copy2(made, building / made.name)
        stamp(building, name)
        said.append(f"{name}: built")
    if failed:
        said.append("build: nothing will be installed, for not all of it could be built")
    else:
        shutil.copy2(CLONE / "deploy/forma_tools.py", building)
        # What an earlier build has left there and this one had no need to make.
        if new.is_dir():
            earlier = folder / "earlier"
            shutil.rmtree(earlier, ignore_errors=True)
            new.rename(earlier)
            for one in list(earlier.iterdir()):
                if not (building / one.name).exists():
                    one.rename(building / one.name)
            shutil.rmtree(earlier)
        building.rename(new)
    print("\n".join(["", *said]))
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
