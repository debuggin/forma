"""Starts the one server of this machine, unless it runs already.

  python forma_start.py PROGRAM FOLDER [session [antigravity]|anew]

FOLDER holds token.txt, projects with a file for each project whose code is to be known and, when something else is to be
set, forma.env with lines NAME=value. It gets stores, forma.log, forma.pid and forma.lock. The settings lie in the file and not in the environment, so that the server is the same whoever starts it.

run.sh runs this. When there is a folder `new` beside the program, as build.py makes it, or with the word anew, the running
server first answers what it was asked and ends, what is new takes its place, and the server starts again. When the new one
does not start, the old one is put back. Claude Code, Codex and Antigravity run this when a session begins; then, with the
word session, the server is told the folder of the session, nothing is replaced, a failure is one line for the agent, and the
session goes on. Antigravity reads that
line only as JSON, so there its name stands behind the word.
"""

import contextlib
import ctypes
import http.client
import json
import os
import re
import runpy
import shutil
import signal
import subprocess
import sys
import time
import urllib.error
import urllib.request
from pathlib import Path

WINDOWS = os.name == "nt"
PATIENCE = 30
# A session waits no longer than this in all. The server starts in one second, and goes on starting when nobody waits.
PATIENCE_OF_SESSION = 5
# Ends another program as Ctrl+C does. It has to leave its own console for that, so it is a program by itself.
CTRL_C = """import ctypes, sys, time
k = ctypes.windll.kernel32
k.FreeConsole()
if not k.AttachConsole(int(sys.argv[1])): sys.exit(1)
k.SetConsoleCtrlHandler(None, 1)
k.GenerateConsoleCtrlEvent(0, 0)
time.sleep(0.2)"""


def path_of_compilers(path):
    """The PATH without the folder of a Unix shell on Windows: its link.exe, which links files, would be taken for the
    linker."""
    folders = path.split(os.pathsep)
    return os.pathsep.join(
        one for one in folders if not all((Path(one) / name).is_file() for name in ("link.exe", "ls.exe"))
    )


def environment(folder):
    """The environment of the server: what forma.env says goes before what is set already. ${NAME} in a value is one that
    a line above has set."""
    found = {"FORMA_LISTEN": "127.0.0.1:8771"}
    found |= {"FORMA_PROJECTS": str(folder / "projects"), "FORMA_STORES": str(folder / "stores")} | dict(os.environ)
    file = folder / "forma.env"
    own = []
    if file.exists():
        for line in file.read_text("utf-8").splitlines():
            name, is_one, value = line.partition("=")
            if is_one and not line.startswith("#"):
                value = re.sub(r"\$\{(\w+)\}", lambda one: found[one[1].upper() if WINDOWS else one[1]], value.strip())
                name = name.strip().upper() if WINDOWS else name.strip()
                found[name] = value
                own.append(name)
    found["FORMA_OVERRIDES"] = " ".join(own)
    # The readers start compilers.
    found["PATH"] = path_of_compilers(found.get("PATH", ""))
    return found


def settings(folder):
    return environment(folder) | {"FORMA_TOKEN": (folder / "token.txt").read_text("utf-8").strip()}


def for_compilers(env):
    return {name: value for name, value in env.items() if name != "FORMA_TOKEN"}


def answers(url):
    """Whether a server is there: it refuses who has no token, and that is answer enough. A closed port of Windows is
    only known after a while, and Claude Code asks for the server only in the first seconds of a session."""
    try:
        urllib.request.urlopen(url, timeout=0.3)
    except urllib.error.HTTPError as refused:
        return refused.code == 401
    except (OSError, http.client.HTTPException):
        return False
    return False


def tell_folder(url, token):
    """Has the server read what has changed where this session works, before anybody asks. It answers before it does so."""
    try:
        here = os.getcwd().encode()
    except OSError:
        return  # The folder is gone.
    asked = urllib.request.Request(url.removesuffix("/mcp") + "/update", here, {"Authorization": f"Bearer {token}"})
    try:
        with urllib.request.urlopen(asked, timeout=0.3) as response:
            return response.read().decode("utf-8")
    except TimeoutError:
        return  # It has been told, and is busy.
    except urllib.error.HTTPError as refused:
        why = "it refuses the token in token.txt" if refused.code == 401 else f"it answers {url} with {refused.code}"
        raise OSError(why) from refused
    except http.client.HTTPException as e:
        raise OSError(f"what answers at {url} is no server of forma") from e


def wait_until(is_so, otherwise, until):
    while not is_so():
        if time.monotonic() > until:
            raise OSError(otherwise)
        time.sleep(0.05)


@contextlib.contextmanager
def alone(folder, until):
    """One at a time: a second server would open the same store before it finds the port taken. The system gives the
    lock back when its holder ends in whatever way."""

    def locked():
        try:
            if WINDOWS:
                file.seek(0)
                msvcrt.locking(file.fileno(), msvcrt.LK_NBLCK, 1)
            else:
                fcntl.flock(file, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except OSError:
            return False
        return True

    if WINDOWS:
        import msvcrt
    else:
        import fcntl
    with (folder / "forma.lock").open("a+b") as file:
        wait_until(locked, "another start has not come to an end", until)
        yield


def program_of(pid):
    """The name of the program that runs under this number, or nothing."""
    if not WINDOWS:
        ps = ["ps", "-p", str(pid), "-o", "stat=,comm="]
        state, _, name = subprocess.run(ps, capture_output=True, text=True, check=False).stdout.strip().partition(" ")
        return "" if state.startswith("Z") else Path(name.strip()).name
    kernel = ctypes.WinDLL("kernel32")
    kernel.OpenProcess.restype = ctypes.c_void_p
    process = ctypes.c_void_p(kernel.OpenProcess(0x1000, False, pid))
    if not process:
        return ""
    name, size, state = ctypes.create_unicode_buffer(1024), ctypes.c_ulong(1024), ctypes.c_ulong()
    kernel.GetExitCodeProcess(process, ctypes.byref(state))
    kernel.QueryFullProcessImageNameW(process, 0, name, ctypes.byref(size))
    kernel.CloseHandle(process)
    return Path(name.value).name if state.value == 259 else ""  # 259: it runs


def running(program, folder):
    """The number of the server that was started here, when it still runs."""
    try:
        pid = int((folder / "forma.pid").read_text("utf-8"))
    except (OSError, ValueError):
        return None
    # A number is given again to other programs. Linux cuts a name after 15 letters.
    return pid if program_of(pid)[:15].lower() == program.name[:15].lower() else None


def start(program, folder, env, url, until=None, session=False):
    """Returns once the server answers."""
    until = until or time.monotonic() + PATIENCE
    if not program.is_file():
        raise OSError(f"{program} is not there")
    tools = program.with_name("forma_tools.py")
    if WINDOWS:
        apart = {"creationflags": subprocess.CREATE_NO_WINDOW | subprocess.NORMAL_PRIORITY_CLASS}
        # Whether Ctrl+C counts is handed down, and the server is told to end with it.
        ctypes.WinDLL("kernel32").SetConsoleCtrlHandler(None, False)
    else:
        apart = {"start_new_session": True}
    log = folder / "forma.log"
    with log.open("ab") as said:
        begun = said.tell()
        # The server can answer while Git and the compilers are still starting.
        source = subprocess.DEVNULL
        if tools.is_file():
            probe = subprocess.Popen([sys.executable, tools], env=for_compilers(env), cwd=folder,
                                     stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=said, **apart)
            source = probe.stdout
            env = env | {"FORMA_DISCOVERY": "session" if session else "start", "FORMA_PYTHON": sys.executable}
        server = subprocess.Popen(
            [program], env=env, cwd=folder,
            stdin=source, stdout=said, stderr=said, **apart,
        )  # fmt: skip
        if source != subprocess.DEVNULL:
            source.close()
    (folder / "forma.pid").write_text(str(server.pid), "utf-8")

    def answers_now():
        if (ended := server.poll()) is not None:
            last = log.read_bytes()[begun:].decode("utf-8", "replace")
            raise OSError(f"it ended with {ended}: {' '.join(last.split())[-300:]}")
        return answers(url)

    wait_until(answers_now, f"it gives no answer at {url} yet", until)
    for line in log.read_bytes()[begun:].decode("utf-8", "replace").splitlines():
        if "could not be opened" in line:
            print(f"run: {line[line.index('the project in') :]}", file=sys.stderr)


def stop(program, folder, url):
    """The server answers what is under way and ends, and its readers with it."""
    pid = running(program, folder)
    if not pid:
        if answers(url):
            raise OSError(f"at {url} answers a server that was not started from here: end that one first")
        return
    if WINDOWS:
        subprocess.run([sys.executable, "-c", CTRL_C, str(pid)], creationflags=0x8, check=False)  # without a console
    else:
        os.kill(pid, signal.SIGTERM)

    def ended():
        return not running(program, folder)

    try:
        wait_until(ended, "", time.monotonic() + PATIENCE)
    except OSError:
        os.kill(pid, signal.SIGTERM if WINDOWS else signal.SIGKILL)
        wait_until(ended, f"the server, process {pid}, does not end")
    if not WINDOWS:
        # Its readers are in its group. Only Linux ends them by itself.
        with contextlib.suppress(ProcessLookupError, PermissionError):
            os.killpg(pid, signal.SIGKILL)


def swap(source, place, kept):
    """What lies in source goes to place, and what it takes the place of goes to kept."""

    def moved():
        try:
            if (place / new.name).exists():
                os.replace(place / new.name, kept / new.name)
            os.replace(new, place / new.name)
        except PermissionError:
            return False  # Windows lets go of a program some time after its end.
        return True

    shutil.rmtree(kept, ignore_errors=True)
    kept.mkdir(exist_ok=True)
    for new in sorted(source.iterdir()):
        wait_until(moved, f"{place / new.name} is in use and cannot be replaced", time.monotonic() + 5)
    source.rmdir()


def replace(program, folder, env, url):
    place = program.parent
    stop(program, folder, url)
    if not (place / "new").is_dir():
        start(program, folder, env, url)
        return
    try:
        swap(place / "new", place, place / "old")
        start(program, folder, env, url)
    except OSError as e:
        stop(program, folder, url)
        swap(place / "old", place, place / "failed")
        start(program, folder, env, url)
        raise OSError(f"{e}. The version before runs again; what did not start lies in {place / 'failed'}") from e


def main():
    # Whole paths: the server starts in FOLDER, whatever folder this was called from.
    program, folder = (Path(given).resolve() for given in sys.argv[1:3])
    if WINDOWS:
        program = program.with_suffix(".exe")
    word = "".join(sys.argv[3:4])
    try:
        env = settings(folder)
        if word == "add":
            if len(sys.argv) != 5:
                raise ValueError("give add the project's folder")
            tools = Path(__file__).resolve().parent.parent / "forma_tools.py"
            runpy.run_path(str(tools))["add"](Path(sys.argv[4]).resolve(), program.parent, for_compilers(env))
            word = "anew"
        url = f"http://{env['FORMA_LISTEN']}/mcp"
        is_new = word != "session" and (word == "anew" or (program.parent / "new").is_dir())
        until = time.monotonic() + (PATIENCE_OF_SESSION if word == "session" else 3 * PATIENCE)
        if is_new or not answers(url):
            with alone(folder, until):
                if is_new:
                    replace(program, folder, env, url)
                elif running(program, folder):
                    wait_until(lambda: answers(url), f"it runs, but gives no answer at {url}", until)
                elif not answers(url):
                    start(program, folder, env, url, until, session=word == "session")
        if word == "session":
            line = tell_folder(url, env["FORMA_TOKEN"])
            if line:
                say(line)
    except (OSError, ValueError, LookupError) as e:
        if word == "session":
            line = f"The code search forma is not there: {e}. Tell the user, and search without it."
            say(line)
            return 0
        print(f"run: {e}", file=sys.stderr)
        return 1
    return 0


def say(line):
    steps = {"injectSteps": [{"systemMessage": {"systemMessage": line}}]}
    print(json.dumps(steps) if sys.argv[4:] == ["antigravity"] else line)


if __name__ == "__main__":
    sys.exit(main())
