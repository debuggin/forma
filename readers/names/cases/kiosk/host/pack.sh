#!/bin/sh
here="$(cd "$(dirname "$0")" && pwd)"
. "$here/names.sh"
cat "$here/../settings/shop.jsonc"
git worktree add -q --detach "$copy" HEAD
cp -a "$copy/scripts" /tmp
sh "$here/$1.sh"
