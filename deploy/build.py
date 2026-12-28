"""Builds the server and every reader whose compiler is on this machine.

  python build.py FOLDER

FOLDER is where the programs run from, apart from the clone, because Windows does not replace a program that runs. What is
built goes into FOLDER/building, which is called FOLDER/new once all is in it, and run.sh puts that in the place of what runs. The compilers are taken from the PATH. What one
of them needs beside that it reads from the environment by itself, as CMake does CMAKE_PREFIX_PATH, CMAKE_GENERATOR and
CMAKE_TOOLCHAIN_FILE.
"""

import os
import shutil
import subprocess
import sys
from pathlib import Path

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parent / "hooks"))
from forma_start import path_of_compilers

CLONE = Path(__file__).resolve().parent.parent
MADE = CLONE / "target" / "deploy"
EXE = ".exe" if os.name == "nt" else ""
# Each program: its compiler, the commands, where they leave it (a folder counts whole), and what to do without one.
PYREFLY = "pyrefly"
WITH_CARGO = ["forma", "forma-lua", "forma-names", "forma-python", "forma-rust", "forma-shell"]
CARGO = ["cargo", "build", "--release", "--locked", "--target-dir", str(MADE)]
PIECES = [
    *(
        (name, "cargo", [[*CARGO, "-p", name]], MADE / "release" / (name + EXE), "install Rust 1.96 or newer")
        for name in WITH_CARGO
    ),
    (
        "forma-go",
        "go",
        [["go", "-C", "readers/go", "build", "-trimpath", "-o", str(MADE / ("forma-go" + EXE)), "."]],
        MADE / ("forma-go" + EXE),
        "install the Go that builds your code",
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
        "install the .NET SDK that builds your code",
    ),
    (
        "forma-cpp",
        "cmake",
        [
            ["cmake", "-S", "readers/cpp", "-B", str(MADE / "cpp"), "-DCMAKE_BUILD_TYPE=Release"],
            ["cmake", "--build", str(MADE / "cpp"), "--config", "Release"],
        ],
        MADE / "cpp" / ("forma-cpp" + EXE),
        "install CMake 3.28 or newer",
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
        "",
    ),
]


def lacks(name, compiler, instead):
    """What this machine does not have for a program."""
    if not shutil.which(compiler):
        return f"{compiler} is not in the PATH: {instead}"
    if name == "forma-cpp" and not (os.environ.get("CMAKE_PREFIX_PATH") or os.environ.get("CMAKE_TOOLCHAIN_FILE")):
        return "CMAKE_PREFIX_PATH does not name LLVM's archive: unpack LLVM 23.1 for this system and set it"
    return ""


def main():
    os.environ["PATH"] = path_of_compilers(os.environ["PATH"])
    folder = Path(sys.argv[1]).resolve()
    new = folder / "new"
    # What is installed belongs together: an older reader beside a new server is slower at best.
    behind = [
        f"{name}: {why}"
        for name, compiler, _, made, instead in PIECES
        if name != PYREFLY and (folder / made.name).exists() and (why := lacks(name, compiler, instead))
    ]
    if behind:
        print("\n".join(["build: nothing was built. These are installed and cannot be built anew here:", *behind]), file=sys.stderr)
        return 1
    # run.sh can be called at any time, and takes whatever is called new.
    building = folder / "building"
    shutil.rmtree(building, ignore_errors=True)
    building.mkdir(parents=True)
    said, failed = [], False
    for name, compiler, commands, made, instead in PIECES:
        if why := lacks(name, compiler, instead):
            said.append(f"{name}: not built, {why}")
            failed |= name == "forma"
            continue
        if name == PYREFLY and any((place / made.name).is_file() for place in (folder, new)):
            said.append(f"{name}: there already")
            continue
        print(f"build: {name}", flush=True)
        # Found by its whole path, so that a program in this folder is not taken for it.
        ended = [
            subprocess.run([shutil.which(compiler), *command[1:]], cwd=CLONE, check=False).returncode
            for command in commands
        ]
        if any(ended) or not made.exists():
            said.append(f"{name}: FAILED, what {compiler} said stands above")
            failed = True
            continue
        if made.is_dir():
            shutil.copytree(made, building / made.name)
        else:
            shutil.copy2(made, building / made.name)
        said.append(f"{name}: built")
    if failed:
        said.append("build: nothing will be installed, for not all of it could be built")
    else:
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
