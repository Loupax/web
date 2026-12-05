#!/bin/sh
# Write an example init.js for a web profile, to use as a starting point (SCRIPTING.md).
#
#   ./init-profile.sh [NAME]          (default profile: default)
#
# Writes $XDG_CONFIG_HOME/web/profiles/NAME/init.js (default ~/.config/web/...) and installs the
# sonar plugin it imports. Existing files are never overwritten.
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

[ -e "$CONFIG/lib/sonar.js" ] || "$HERE/plugins/install.sh" --dest "$CONFIG/lib"

mkdir -p "$CONFIG/profiles/$NAME"
cat > "$FILE" <<'JS'
import { setupSonar } from "../../lib/sonar.js";

// The editor for :fieldEdit; %s is the file. It must not return before you close it.
web.settings.editor = ["foot", "-e", "nvim", "%s"];
web.settings.leader = "<Space>";

// Pages to open at start.
web.on("ready", () => {
	web.cmd("go https://example.com");
	web.cmd("new https://example.org");
});

// Edit the focused text field in the editor.
web.map("n", "<C-i>", ":fieldEdit<CR>");
web.map("i", "<C-i>", ":fieldEdit<CR>");

// Repeat the last command.
web.map("n", ".", ":@:<CR>");

// Previous, next and last shown buffer.
web.map("n", "<lt>", ":bp<CR>");
web.map("n", ">", ":bn<CR>");
web.map("n", "<C-^>", ":bufferAlternate<CR>");
web.map("i", "<C-^>", ":bufferAlternate<CR>");

// Finder over buffers, page text, bookmarks and history (plugins/sonar.js).
setupSonar();
JS
echo "wrote $FILE"
