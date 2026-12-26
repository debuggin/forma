#!/bin/sh
# Builds the server and every reader whose compiler is on this machine, and says of each other one what is missing.
#   sh build.sh <the folder the programs run from>
# What is built lies in the folder `new` there, until run.sh puts it in the place of what runs.
set -eu
FOLDER=${1:?name the folder the programs run from, outside this clone}
for PYTHON in python3 python; do
  "$PYTHON" -c 'import tomllib' 2>/dev/null && exec "$PYTHON" "$(dirname "$0")/build.py" "$FOLDER"
done
echo "build: this needs Python 3.11 or newer" >&2
exit 1
