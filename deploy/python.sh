# Shared by build, run and install. Use the same interpreter in the installed hooks.
export PYTHONUTF8=1
best=0
try_python() {
  [ -x "$1" ] && [ -s "$1" ] || return 0
  # Git Bash sees both Store Python and the installer shortcut as links.
  # Identify the shortcut without executing it, even for an explicit PYTHON.
  case "$1" in
    *[Ww]indows[Aa]pps*)
      target=$(readlink "$1" 2>/dev/null) || { [ ! -L "$1" ] || return 0; }
      case "$target" in *AppInstallerPythonRedirector.exe) return 0 ;; esac
      ;;
  esac
  version=$("$1" -c 'import sys, tomllib; print(sys.hexversion if sys.version_info >= (3, 11) else 0)' 2>/dev/null) || return 0
  if [ "$version" -gt "$best" ]; then
    best=$version
    python=$1
  fi
}
if [ -n "${PYTHON:-}" ]; then
  try_python "$(command -v "$PYTHON" || :)"
  if [ "$best" -eq 0 ]; then echo 'Forma: inherited PYTHON is unusable, looking elsewhere' >&2; fi
fi
if [ "$best" -eq 0 ]; then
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
  if [ "${OS:-}" = Windows_NT ]; then get='winget install Python.Python.3.13'
  elif command -v brew >/dev/null; then get='brew install python'
  elif command -v apt >/dev/null; then get='sudo apt install python3'
  elif command -v dnf >/dev/null; then get='sudo dnf install python3'
  elif command -v pacman >/dev/null; then get='sudo pacman -S python'
  else get='https://www.python.org/downloads/'
  fi
  echo "Forma needs Python 3.11 or newer: $get" >&2
  exit 1
fi
