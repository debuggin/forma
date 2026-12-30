"""Install just the downloaded release, without a checkout, compiler or agent account."""

import json
import os
from pathlib import Path
import secrets
import shutil
import socket
import subprocess
import sys
import tempfile
import tomllib
import urllib.request


def agent():
    """Stand in for the Codex CLI. Use what install.sh wrote to ask the real server."""
    home = Path.home()
    server = tomllib.loads((home / ".codex/config.toml").read_text("utf-8"))["mcp_servers"]["forma"]
    headers = dict(server["http_headers"], Accept="application/json, text/event-stream")
    headers["Content-Type"] = "application/json"

    def ask(method, **params):
        message = {"jsonrpc": "2.0", "id": 1, "method": method, "params": params}
        request = urllib.request.Request(server["url"], json.dumps(message).encode(), headers)
        with urllib.request.urlopen(request) as reply:
            return json.load(reply)["result"]

    info = ask("initialize", protocolVersion="2025-06-18", capabilities={},
               clientInfo={"name": "trial", "version": "1"})["serverInfo"]
    if info["name"] != "forma" or info["version"] != os.environ["VERSION"]:
        sys.exit(f"Unexpected server: {info}")
    reply = ask("tools/call", name="grep", arguments={"path": [str(home / "shop")], "pattern": "fare"})
    answer = reply["content"][0]["text"]
    for expected in ("fn fare", "Rust 1.96", "Go 1.27.4", ".NET 11 SDK", "Node.js 18", "compile_commands.json"):
        if expected not in answer:
            sys.exit(f"Missing {expected} in {answer}")
    print(json.dumps({"type": "item.completed", "item": {"type": "mcp_tool_call", "server": "forma",
                                                        "status": "completed", "result": reply}}))


def trial(home, archive):
    windows = os.name == "nt"
    system = Path(os.environ["SystemRoot"]) / "System32" if windows else Path("/usr/bin")
    place = home / ".forma"
    place.mkdir()
    subprocess.run([system / ("tar.exe" if windows else "tar"), "-xf", archive, "-C", place], check=True)
    sys.path.insert(0, str(place / "deploy/hooks"))
    import forma_start

    # No installed agents on PATH. The only one install.sh finds calls this script.
    client = home / ("codex.cmd" if windows else "codex")
    client.write_text(("@echo off\n" if windows else "#!/bin/sh\n") +
                      f'"{sys.executable}" "{Path(__file__).resolve()}" agent\n')
    client.chmod(0o755)
    dirs = [home, system, Path(shutil.which("sh")).parent, Path(shutil.which("git")).parent,
            Path(sys.executable).parent, Path("/bin")]
    env = {k: os.environ[k] for k in ("SystemRoot", "COMSPEC", "PATHEXT", "WINDIR", "LANG") if k in os.environ}
    env.update(HOME=str(home), USERPROFILE=str(home), PATH=os.pathsep.join(map(str, dirs)),
               TMP=str(home), TEMP=str(home), TMPDIR=str(home), VERSION=archive.name.removeprefix("forma-").rsplit("-", 2)[0])

    def run(*cmd):
        subprocess.run(cmd, cwd=place, env=env, check=True)

    root = home / "shop"
    run("git", "init", "-q", root)
    for ext in ("rs", "go", "cs", "ts", "cpp"):
        (root / f"shop.{ext}").write_text("fn fare() {}\n")
    (place / "projects").mkdir()
    (place / "projects/shop.json").write_text(json.dumps({"built": str(root), "readers": {}}))
    with socket.socket() as port:
        port.bind(("127.0.0.1", 0))
        listen = f"127.0.0.1:{port.getsockname()[1]}"
    # Even tools in the runner's standard installation folders must be absent for this check.
    missing = "".join(f"{key}={home / 'absent'}\n" for key in ("CARGO", "RUSTC", "GOROOT", "DOTNET_ROOT", "NODE"))
    (place / "forma.env").write_text(f"FORMA_LISTEN={listen}\n" + missing, encoding="utf-8")
    (place / "token.txt").write_text(secrets.token_hex(32))
    try:
        run("sh", "deploy/run.sh")
        run("sh", "deploy/install.sh", "put")
        hooks = home / ".codex/hooks.json"
        if "forma_start.py" not in hooks.read_text("utf-8"):
            sys.exit("No session hook")
        run("sh", "deploy/install.sh", "out")
        for file in (home / ".codex").rglob("*"):
            if file.is_file() and "forma" in file.read_text("utf-8"):
                sys.exit(f"Forma remains in {file.name}")
    finally:
        forma_start.stop(place / ("forma.exe" if windows else "forma"), place, f"http://{listen}/mcp")
    print(f"Forma {env['VERSION']} installed, answered grep, named missing tools and was removed")


if sys.argv[1] == "agent":
    agent()
else:
    with tempfile.TemporaryDirectory() as folder:
        trial(Path(folder).resolve(), Path(sys.argv[1]).resolve())
