#!/bin/sh
# Builds the server and every reader whose compiler is on this machine, and says of each other one what is missing.
#   sh build.sh [<the folder the programs run from>]      ~/.forma, when none is named
# What is built lies in the folder `new` there, until run.sh puts it in the place of what runs.
set -eu
FOLDER=${1:-$HOME/.forma}
HERE=$(dirname "$0")
. "$HERE/python.sh"
exec "$python" "$HERE/build.py" "$FOLDER"
