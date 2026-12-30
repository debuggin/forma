"""Build with deploy/build.sh, test its output, and ship what run.sh installs."""

import hashlib
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile
import tomllib

sys.path.insert(0, str(Path("deploy").resolve()))
import forma_tools

platform = sys.argv[1]
version = tomllib.loads(Path("Cargo.toml").read_text("utf-8"))["package"]["version"]
if os.getenv("TAG") and os.environ["TAG"] != f"v{version}":
    sys.exit(f"Expected tag v{version}")

work = Path(os.environ["RUNNER_TEMP"]) / "forma"
new = work / "new"
new.mkdir(parents=True)
exe = ".exe" if os.name == "nt" else ""
tar = Path(os.environ["SystemRoot"]) / "System32/tar.exe" if exe else "tar"
cpu = "x86_64" if platform.endswith("-x64") else "arm64"


def run(*args, **kwargs):
    print("+", *args, flush=True)
    subprocess.run(args, check=True, **kwargs)


def fetch(url, expected):
    path = work / url.split("/")[-1]
    run("curl", "-fsSL", url, "-o", path)
    with path.open("rb") as data:
        if hashlib.file_digest(data, "sha256").hexdigest() != expected:
            sys.exit(f"Checksum mismatch for {url}")
    return path


# build.sh keeps a Pyrefly already in new/. Use the same release its source build uses.
pyrefly = {
    "windows-x64": "79500236ecce3e7100c6a5aa17a657f97e584b02393edce4b7d4a502f9692d85",
    "linux-x64": "249cd42414923d4bf3df7db7f2f1d6bb7b2fd4d101389a1bf50844b10bd21f4f",
    "linux-arm64": "935e4189a97ae137746fe92c4e60099a4cc3dd3c09aa4a6bb4e1ac3a48c64d2b",
    "macos-arm64": "2b56872d1041d012c9cb996559035c2a33a7a08b9667e8ac456c552b385b490f",
    "macos-x64": "7063d85e94203a1469f00fbcd2b2f8a6843eefffc11245e3a529a9a84017b00a",
}
name = f"pyrefly-{platform.split('-')[0]}-{cpu}" + (".zip" if exe else ".tar.gz")
url = "https://github.com/facebook/pyrefly/releases/download/1.5.3/"
run(tar, "-xf", fetch(url + name, pyrefly[platform]), "-C", new, "pyrefly" + exe)
run(new / ("pyrefly" + exe), "--version")

env = os.environ.copy()
if sys.platform == "darwin":
    # LLVM publishes no Intel Mac archive. Use MacPorts' static libraries with Xcode on both Macs.
    llvm, clang = {
        "x86_64": ("c1b5b097a38e88428b87fd9a47513a7aa7e23bf9da25d76fd2c9283c77bbf2fc",
                   "222fa7ddbd7501b477a2b083fc3f5b6360c894520f2d71fe6fedc0807ff3f5e7"),
        "arm64": ("556880fe8b8036a7d4f93ca00910a81f24f65d0735060f70923e9f934a07fb92",
                  "551544514cdff2be6f167c3cc3b0ef3e94a28a0bfbddf21c04f34ad7982166bd"),
    }[cpu]
    for package, variant, digest in [("llvm", "", llvm), ("clang", "+analyzer", clang)]:
        url = f"https://packages.macports.org/{package}-23/{package}-23-23.1.6_1{variant}.darwin_25.{cpu}.tbz2"
        run(tar, "-xf", fetch(url, digest), "-C", work, "./opt/local/libexec/llvm-23")
    zstd = subprocess.check_output(["brew", "--prefix", "zstd"], text=True).strip()
    env.update(LLVM_ROOT=str(work / "opt/local/libexec/llvm-23"), CC="clang", CXX="clang++",
               LDFLAGS=f"-lz {zstd}/lib/libzstd.a -framework CoreServices")
else:
    name, digest = {
        "windows-x64": ("clang+llvm-23.1.5-x86_64-pc-windows-msvc",
                        "62fdada7f6fa2b73856486dfbbdba3d2c1882991621615bcb55c60207611c6d4"),
        "linux-x64": ("LLVM-23.1.5-Linux-X64", "f72edb0b36580ece7f52e23858f00c18fad4e87395ea7ad05d7e55c39f8fc78a"),
        "linux-arm64": ("LLVM-23.1.5-Linux-ARM64", "44f1e4b7a125b2763d56386a199928dd57ec32e151cc6042dce2f7b0da7bb651"),
    }[platform]
    archive = fetch(f"https://github.com/llvm/llvm-project/releases/download/llvmorg-23.1.5/{name}.tar.xz", digest)
    # The full Linux archive includes other toolchains that don't fit on the runner.
    parts = [] if exe else ["--wildcards", "*/bin/clang", "*/bin/clang++", "*/bin/clang-23",
                            "*/include/*", "*/lib/lib*.a", "*/lib/clang/*"]
    run(tar, "-xf", archive, "-C", work, *parts)
    archive.unlink()
    env["LLVM_ROOT"] = str(work / name)

env["DebugType"] = "none"
env["CARGO_ENCODED_RUSTFLAGS"] = f"--remap-path-prefix={Path.home()}=~\x1f--remap-path-prefix={Path.cwd()}=/forma"
run("sh", "deploy/build.sh", work, env=env)
for name in ("cpp", "csharp", "go", "lua", "names", "python", "rust", "shell", "typescript"):
    if not (new / f"forma-{name}").is_dir() and not (new / f"forma-{name}{exe}").is_file():
        sys.exit(f"Missing reader: {name}")

os.environ.update(FORMA_CPP=str(new / ("forma-cpp" + exe)),
                  FORMA_CSHARP=str(new / "forma-csharp" / ("forma-csharp" + exe)),
                  FORMA_PYREFLY=str(new / ("pyrefly" + exe)),
                  FORMA_TEST_PROGRAM=str(new / ("forma" + exe)))
# The .NET launcher needs the SDK's root even when dotnet is on PATH, just as at server startup.
reader_env, missing = forma_tools.runtime(forma_tools.Tools(os.environ.copy()), ["csharp"])
if missing:
    sys.exit(missing["csharp"])
run("cargo", "test", "--locked", "--test", "cpp", "--test", "csharp", "--", "--ignored", env=reader_env)
run("cargo", "test", "--locked", "-p", "forma-python", "--", "--ignored")
run("go", "-C", "readers/go", "test")
# The first test needs the original npm layout, the second the bundled compiler.
typescript, = Path("target/deploy").glob("typescript-*.tgz")
run(tar, "-xf", typescript, "-C", work)
run("node", "readers/typescript/test.cjs", work / "package")
run("node", "readers/typescript/svelte.test.cjs", new / "forma-typescript")
run(sys.executable, "-m", "unittest", "discover", "-s", "deploy")


def anonymous(entry):
    entry.uid = entry.gid = 0
    entry.uname = entry.gname = ""
    return entry


dist = Path("dist")
dist.mkdir()
with tarfile.open(dist / f"forma-{version}-{platform}.tar.gz", "w:gz") as release:
    release.add(new, "new", filter=anonymous)
    release.add("grammars/lua/LICENSE", "LICENSE-tree-sitter-lua", filter=anonymous)
    go = Path(subprocess.check_output(["go", "env", "GOROOT"], text=True).strip())
    release.add(go / "LICENSE", "LICENSE-go", filter=anonymous)
    for file in ("LICENSE", "NOTICE", "deploy/README.md", "deploy/run.sh", "deploy/python.sh",
                 "deploy/install.sh", "deploy/agents.py", "deploy/hooks.json", "deploy/hooks/forma_start.py"):
        release.add(file, filter=anonymous)
    for project, path, digest in [
        ("pyrefly", "facebook/pyrefly/1.5.3/LICENSE", "da6d3703ed11cbe42bd212c725957c98da23cbff1998c05fa4b3d976d1a58e93"),
        ("roslyn", "dotnet/roslyn/5086e846d15d8bcc37b26243594f4ae13a977662/License.txt",
         "ae48df11a335dc1a615f4f938b69cba73bcf4485c4f97af49b38efb0f216353b"),
        ("llvm", "llvm/llvm-project/llvmorg-23.1.5/llvm/LICENSE.TXT", "8d85c1057d742e597985c7d4e6320b015a9139385cff4cbae06ffc0ebe89afee"),
        ("clang", "llvm/llvm-project/llvmorg-23.1.5/clang/LICENSE.TXT", "ebcd9bbf783a73d05c53ba4d586b8d5813dcdf3bbec50265860ccc885e606f47"),
    ]:
        release.add(fetch("https://raw.githubusercontent.com/" + path, digest), f"LICENSE-{project}", filter=anonymous)
shutil.copyfile(".github/trial.py", dist / f"trial-{platform}.py")
