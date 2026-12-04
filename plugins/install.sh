#!/bin/sh
# Copy web/plugins/*.js into $XDG_CONFIG_HOME/web/lib/ (default ~/.config/web/lib/).
#
#   web/plugins/install.sh [--dest DIR]
#
# Copies rather than symlinks because web's module loader resolves symlinks and
# confines imports to $XDG_CONFIG_HOME/web/ (SCRIPTING.md "Modules").
set -eu

DEST=${XDG_CONFIG_HOME:-$HOME/.config}/web/lib
while [ $# -gt 0 ]; do
  case $1 in
    --dest) DEST=${2:?--dest needs a directory}; shift 2 ;;
    --dest=*) DEST=${1#--dest=}; shift ;;
    -h|--help) sed -n '2,7p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    *) echo "install.sh: unknown argument $1" >&2; exit 2 ;;
  esac
done

HERE=$(cd "$(dirname "$0")" && pwd)
mkdir -p "$DEST"

count=0
for f in "$HERE"/*.js; do
  [ -f "$f" ] || continue
  cp "$f" "$DEST/$(basename "$f")"
  echo "installed $(basename "$f") -> $DEST/$(basename "$f")"
  count=$((count + 1))
done

if [ "$count" -eq 0 ]; then
  echo "install.sh: no .js plugins found in $HERE" >&2
  exit 1
fi
