#!/bin/sh
cd "$(dirname "$0")/.." || exit
. ./lib/say.sh
build() { say build; } #-> say
clean() { say clean; } #-> say
nothing_here
"$@" #? "$@", build, clean, say
