# Shared by build, run and install. Use the same interpreter in the installed hooks.
export PYTHONUTF8=1
best=0
try_python() {
  case "$1" in */WindowsApps/python*|'') return ;; esac
  [ -x "$1" ] || return 0
  version=$("$1" -c 'import sys, tomllib; print(sys.hexversion if sys.version_info >= (3, 11) else 0)' 2>/dev/null) || return 0
  if [ "$version" -gt "$best" ]; then
    best=$version
    python=$1
  fi
}
if [ -n "${PYTHON:-}" ]; then
  try_python "$(command -v "$PYTHON" || :)"
else
  # PATH may contain several versions, or only a versioned name.
  saved=$IFS
  IFS=:
  for dir in $PATH /usr/local/bin /opt/homebrew/bin "$HOME/.local/bin" \
      "${LOCALAPPDATA:-/nonexistent}"/Programs/Python/Python3* "${PROGRAMFILES:-/nonexistent}"/Python3*; do
    for candidate in "$dir/python3" "$dir/python" "$dir"/python3.[0-9][0-9]; do
      try_python "$candidate"
    done
  done
  IFS=$saved
  if [ "$best" -eq 0 ]; then try_python "$(command -v py || :)"; fi
fi
if [ "$best" -eq 0 ]; then
  echo "Forma needs Python 3.11 or newer. Install from https://www.python.org/downloads/" >&2
  exit 1
fi
