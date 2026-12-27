#!/bin/sh
# Puts Forma into every agent on this machine, with its hook: each account of Claude Code, Codex and
# Antigravity, on Windows, Linux and macOS.
#   sh install.sh [show]      says what would change, and changes nothing
#   sh install.sh put         changes it, then makes each agent call the server
#   sh install.sh out         takes it out again
#   sh install.sh ask         only makes each agent call
# FORMA_CREDENTIALS names the folder that run.sh takes, ~/.forma when it is not set, and FORMA_PROGRAM the program, which
# lies there when it is not set. A server whose entries go when this one comes is named after the first word:
# sh install.sh put <its name>. Run it where the agents run.
# The program that does it is agents.py beside this file, which knows no server by itself.
set -eu
FORMA_CREDENTIALS=${FORMA_CREDENTIALS:-$HOME/.forma}
FORMA_PROGRAM=${FORMA_PROGRAM:-$FORMA_CREDENTIALS/forma}
# A folder as every program knows it: the shell of Git on Windows has a form of its own.
whole() {
  (cd "$1" && { pwd -W 2>/dev/null || pwd; })
}
[ -f "$FORMA_PROGRAM" ] || { echo "install: $FORMA_PROGRAM is not there" >&2; exit 1; }
HERE=$(whole "$(dirname "$0")")
FORMA_CREDENTIALS=$(whole "$FORMA_CREDENTIALS")
FORMA_PROGRAM=$(whole "$(dirname "$FORMA_PROGRAM")")/$(basename "$FORMA_PROGRAM")
export FORMA_CREDENTIALS FORMA_PROGRAM
TOKEN=$FORMA_CREDENTIALS/token.txt
LISTEN=${FORMA_LISTEN:-127.0.0.1:8771}
if [ -f "$FORMA_CREDENTIALS/forma.env" ]; then
  SET=$(sed -n 's/^FORMA_LISTEN=//p' "$FORMA_CREDENTIALS/forma.env" | tr -d '\r')
  LISTEN=${SET:-$LISTEN}
fi
for PYTHON in python3 python; do
  "$PYTHON" -c 'import tomllib' 2>/dev/null && exec "$PYTHON" "$HERE/agents.py" "${1:-show}" "$HERE" forma \
    "http://$LISTEN/mcp" "$TOKEN" "$TOKEN" \
    grep "{\"pattern\": \"^# Running Forma\", \"path\": [\"$HERE/README.md\"]}" "${2:-}"
done
echo "install: this needs Python 3.11 or newer" >&2
exit 1
