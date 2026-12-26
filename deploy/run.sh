#!/bin/sh
# Starts the one server of this machine, which every agent asks: http://127.0.0.1:8771/mcp. When it runs already,
# nothing happens.
#   FORMA_CREDENTIALS=<folder> sh run.sh <the program forma> [anew]
# When build.sh has made something new, or with the word anew, after a change of the settings, the running server answers
# what it was asked, what is new takes its place, and it starts again.
# The folder holds token.txt and forma.env with the settings, lines like FORMA_LISTEN=127.0.0.1:8771; keep it outside any
# repository. What the server says goes into forma.log beside them.
# It is a program on the machine and not in a container, because it reads the files where the agents work on them. It
# starts without a window, at normal priority, and goes on when this shell ends. Nothing starts it with the machine; the
# hook that install.sh brings does it when a session of Claude Code begins.
set -eu
: "${FORMA_CREDENTIALS:?name the folder with token.txt}"
PROGRAM=${1:?name the program forma, in the folder that build.sh was given}
for PYTHON in python3 python; do
  "$PYTHON" -c 'import tomllib' 2>/dev/null \
    && exec "$PYTHON" "$(dirname "$0")/hooks/forma_start.py" "$PROGRAM" "$FORMA_CREDENTIALS" ${2:+"$2"}
done
echo "run: this needs Python 3.11 or newer" >&2
exit 1
