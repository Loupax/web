#!/bin/sh
# Make web the default browser: the handler for http, https and html files.
#
#   set-default-browser.sh
#
# Run install.sh first (it writes the menu entry). This adds the MimeType line to
# $XDG_DATA_HOME/applications/web.desktop (install.sh keeps it on later installs), refreshes the
# desktop database, and records web.desktop as the default in the user's mimeapps.list
# ($XDG_CONFIG_HOME/mimeapps.list, default ~/.config/mimeapps.list). It uses xdg-settings / xdg-mime
# when they are installed and edits mimeapps.list itself when they are not. No root.
#
# To undo: pick another browser in your desktop's settings (or `xdg-settings set default-web-browser
# OTHER.desktop`), and delete the MimeType= line from web.desktop to stop web being offered at all.
set -eu

case ${1:-} in
  -h|--help) sed -n '2,12p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
  "") ;;
  *) echo "set-default-browser.sh: unknown argument $1" >&2; exit 2 ;;
esac

APPS=${XDG_DATA_HOME:-$HOME/.local/share}/applications
DESKTOP=$APPS/web.desktop
MIMES="x-scheme-handler/http x-scheme-handler/https text/html application/xhtml+xml"
[ -f "$DESKTOP" ] || { echo "set-default-browser.sh: $DESKTOP not found (run ./install.sh first)" >&2; exit 1; }

# 1. The menu entry declares what it can open.
LIST=$(echo $MIMES | tr ' ' ';')
TMP=$APPS/.web-mime.desktop
grep -v '^MimeType=' "$DESKTOP" > "$TMP"
echo "MimeType=$LIST;" >> "$TMP"
if command -v desktop-file-validate >/dev/null 2>&1; then
  desktop-file-validate "$TMP" || echo "set-default-browser.sh: warning: desktop-file-validate complained" >&2
fi
mv -f "$TMP" "$DESKTOP"
if command -v update-desktop-database >/dev/null 2>&1; then
  update-desktop-database "$APPS" >/dev/null 2>&1 || true
fi

# 2. The user's defaults.
if command -v xdg-settings >/dev/null 2>&1 && command -v xdg-mime >/dev/null 2>&1; then
  xdg-settings set default-web-browser web.desktop
  for m in $MIMES; do xdg-mime default web.desktop "$m"; done
else
  CONF=${XDG_CONFIG_HOME:-$HOME/.config}
  FILE=$CONF/mimeapps.list
  mkdir -p "$CONF"
  [ -f "$FILE" ] || : > "$FILE"
  # Rewrite [Default Applications]: drop our types' old lines, add ours, create the section if absent.
  awk -v mimes="$MIMES" '
    BEGIN { n = split(mimes, M, " "); for (i = 1; i <= n; i++) want[M[i]] = 1 }
    function emit(   i) { for (i = 1; i <= n; i++) print M[i] "=web.desktop"; done = 1 }
    /^\[/ { if (insec && !done) emit(); insec = ($0 == "[Default Applications]"); if (insec) seen = 1 }
    insec { split($0, kv, "="); if (kv[1] in want) next }
    { print }
    END { if (insec && !done) emit(); if (!seen) { print "[Default Applications]"; emit() } }
  ' "$FILE" > "$FILE.web-new"
  mv -f "$FILE.web-new" "$FILE"
fi
echo "set-default-browser.sh: web is now the default browser ($DESKTOP)"
