#!/bin/sh
# Starts the one server of this machine, which every agent asks: http://127.0.0.1:8771/mcp. When it runs already,
# nothing happens.
#   sh run.sh [<the program forma>] [anew]
# When build.sh has made something new, or with the word anew, after a change of the settings, the running server answers
# what it was asked, what is new takes its place, and it starts again.
# The folder FORMA_CREDENTIALS, ~/.forma when it is not set, holds token.txt, the folder projects with a file for each
# project, and forma.env with settings, lines like FORMA_LISTEN=127.0.0.1:8771. What the server says goes into forma.log
# there. The program lies there too, when none is named.
# It is a program on the machine and not in a container, because it reads the files where the agents work on them. It
# starts without a window, at normal priority, and goes on when this shell ends. Nothing starts it with the machine; the
# hook that install.sh brings does it when a session of an agent begins.
set -eu
FORMA_CREDENTIALS=${FORMA_CREDENTIALS:-$HOME/.forma}
PROGRAM=$FORMA_CREDENTIALS/forma
if [ $# -gt 0 ] && [ "$1" != anew ] && [ "$1" != add ]; then
  PROGRAM=$1
  shift
fi
HERE=$(dirname "$0")
. "$HERE/python.sh"
exec "$python" "$HERE/hooks/forma_start.py" "$PROGRAM" "$FORMA_CREDENTIALS" "$@"
