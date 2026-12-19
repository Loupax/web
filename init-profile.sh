#!/bin/sh
# Write an example init.js for a web profile, to use as a starting point (SCRIPTING.md).
#
#   ./init-profile.sh [NAME]          (default profile: default)
#
# Writes $XDG_CONFIG_HOME/web/profiles/NAME/init.js (default ~/.config/web/...) and installs the
# plugins it uses. An existing init.js is never overwritten.
set -eu

case ${1:-} in
  -h|--help) sed -n '2,7p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
esac
NAME=${1:-default}
case $NAME in
  *[!A-Za-z0-9_-]*) echo "init-profile.sh: profile names are letters, digits, _ and -: $NAME" >&2; exit 2 ;;
esac

HERE=$(cd "$(dirname "$0")" && pwd)
CONFIG=${XDG_CONFIG_HOME:-$HOME/.config}/web
FILE=$CONFIG/profiles/$NAME/init.js

if [ -e "$FILE" ]; then
  echo "init-profile.sh: $FILE already exists, left as it is" >&2
  exit 1
fi

need_plugins=0
for f in "$HERE"/plugins/*.js; do
  [ -f "$f" ] || continue
  if [ ! -e "$CONFIG/lib/$(basename "$f")" ]; then
    need_plugins=1
    break
  fi
done
if [ "$need_plugins" = 1 ]; then
  "$HERE/plugins/install.sh" --dest "$CONFIG/lib"
fi

mkdir -p "$CONFIG/profiles/$NAME"
cat > "$FILE" <<'JS'
import { startPages } from "../../lib/prelude.js";

// Open start pages on launch and jump to them with '<mark> (e.g. 'e, 'o) or :Command.
// startPages([
//   { mark: "e", url: "https://example.com", command: "Example" },
//   { mark: "o", url: "https://example.org" },
// ]);

// Open a new buffer at google.com on Ctrl-t in NORMAL ("n") and INPUT ("i") modes.
// web.map("n", "<C-t>", ":new https://google.com<CR>");
// web.map("i", "<C-t>", ":new https://google.com<CR>");
JS
echo "wrote $FILE"
