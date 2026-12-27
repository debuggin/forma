#!/usr/bin/env bash
# Behind `#->` stands what a line calls, behind `#~` what it only names, behind `#?` what is not settled.
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
. "$here/lib/say.sh"
source lib/more.sh
late || true
early() { late "$@"; } #-> late
late() { say "$1"; } #-> say
function run {
  local name=$1
  shift
  "$@" #? "$@"
}
again() { time run "$@"; } #-> run
paint::red() { printf 'red %s\n' "$1"; }
early now #-> early
run first say one #-> run #~ say
again first late two #-> again #~ late
paint::red x #-> paint::red
trap 'say bye' EXIT #-> say
trap early INT #-> early
( hidden() { say in; }; hidden ) #-> say, hidden
hidden || true
if \late b; then :; fi #-> late
"late" c #-> late
command late d || true
/usr/bin/late e || true
for i in 1 2; do soon "$i" || true; soon() { :; }; done #-> soon
if [ -n "${X:-}" ]; then pick() { :; }; else pick() { say no; }; fi #-> say
pick #? pick
x=$(late "$(say deep)") #-> late, say
cat <<EOF
$(late in a text) #-> late
late in a text
EOF
name=late
"$name" z #? "$name", late
"paint::$x" || true #? "paint::$x", paint::red
held="late -v"
$held #? $held, late
list=(late say)
"${list[@]}" #? "${list[@]}", late
from_more | grep -E 'a$|b' | head -20 #-> from_more
from_more | grep -E '^c$|d' 2>/dev/null | head -3 #-> from_more
from_more #-> from_more
eval "late $x" #? eval, late
export -f say #~ say
bash -c 'say a; late b' _ || true #-> say
command -v late >/dev/null #~ late
echo late say
from_more | while read -r l; do say "$l"; done #-> from_more, say
unset -f late
late || true
