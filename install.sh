#!/bin/sh
# Install web (the shell) and web-host-cef (Chromium) with CEF's runtime files, no root.
#
#   install.sh [--prefix DIR] [--no-build]       (default prefix: $HOME/.local)
#
# Layout:
#   PREFIX/lib/web/<version>/   web, web-host-cef, libcef.so, *.pak, icudtl.dat, snapshots, locales/ ...
#   PREFIX/lib/web/current      symlink to the newest <version>
#   PREFIX/bin/web              symlink to ../lib/web/current/web
#   $XDG_DATA_HOME/applications/web.desktop   menu entry (default ~/.local/share/applications),
#                               Exec is the absolute PREFIX/bin/web: the desktop session's PATH
#                               has no ~/.local/bin. No MimeType unless set-default-browser.sh added one.
#   $XDG_CONFIG_HOME/web/lib/*.js             bundled plugins (installed via plugins/install.sh)
#   $XDG_CONFIG_HOME/web/profiles/default/init.js   starter profile script (created via
#                               init-profile.sh if missing; an existing file is never overwritten)
#
# Why a symlink and no wrapper: the shell looks for `web-host-cef` next to its own
# executable (std::env::current_exe resolves symlinks), and the host finds libcef.so and
# its resources next to itself (rpath $ORIGIN). So `web` on PATH needs no wrapper, no
# environment variable and no change to the shell.
#
# A running web is never broken by a reinstall: each install goes to a NEW version dir
# (staged under a hidden name, renamed into place when complete) and then `current` is
# switched with an atomic rename. The previous version stays (running browsers keep
# using it); older ones are removed.
#
# Env: CEF_PATH (CEF cache root, default $HOME/.cache/web-spike/cef, as host-cef/README.md),
#      or CEF_PATH=$HOME/.cache/web-cef-build/dist for the local proprietary-codecs build
#      (H.264/AAC; tools/cef-build/README.md; never publish that install),
#      WEB_BUILD_DIR (cargo target dirs go to $WEB_BUILD_DIR/shell and /host-cef; default:
#      <crate>/target). Nothing is built in /tmp.
set -eu

PREFIX=${HOME}/.local
BUILD=1
while [ $# -gt 0 ]; do
  case $1 in
    --prefix) PREFIX=${2:?--prefix needs a directory}; shift 2 ;;
    --prefix=*) PREFIX=${1#--prefix=}; shift ;;
    --no-build) BUILD=0; shift ;;
    -h|--help) sed -n '2,31p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    *) echo "install.sh: unknown argument $1" >&2; exit 2 ;;
  esac
done

HERE=$(cd "$(dirname "$0")" && pwd)
case $PREFIX in /*) ;; *) PREFIX=$(pwd)/$PREFIX ;; esac

if [ "$BUILD" = 1 ]; then
  export CEF_PATH=${CEF_PATH:-$HOME/.cache/web-spike/cef}
  export CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS:-4}
  for crate in shell host-cef; do
    if [ -n "${WEB_BUILD_DIR:-}" ]; then
      CARGO_TARGET_DIR=$WEB_BUILD_DIR/$crate
      export CARGO_TARGET_DIR
    else
      unset CARGO_TARGET_DIR
    fi
    echo "install.sh: building web/$crate (release)" >&2
    (cd "$HERE/$crate" && nice -n 19 ionice -c3 cargo build --release)
  done
fi

if [ -n "${WEB_BUILD_DIR:-}" ]; then
  SHELL_OUT=$WEB_BUILD_DIR/shell/release
  HOST_OUT=$WEB_BUILD_DIR/host-cef/release
else
  SHELL_OUT=$HERE/shell/target/release
  HOST_OUT=$HERE/host-cef/target/release
fi
for f in "$SHELL_OUT/web" "$HOST_OUT/web-host-cef" "$HOST_OUT/libcef.so"; do
  [ -f "$f" ] || { echo "install.sh: missing $f (build first)" >&2; exit 1; }
done

LIB=$PREFIX/lib/web
VER=$(date +%Y%m%d-%H%M%S)-$(git -C "$HERE" rev-parse --short HEAD 2>/dev/null || echo nogit)
mkdir -p "$LIB" "$PREFIX/bin"
STAGE=$LIB/.stage-$$
rm -rf "$STAGE"
mkdir "$STAGE"
trap 'rm -rf "$STAGE"' EXIT INT TERM

cp "$SHELL_OUT/web" "$STAGE/web"
cp "$HOST_OUT/web-host-cef" "$STAGE/web-host-cef"
# The CEF runtime: what build.rs links next to the host (chrome-sandbox is not needed:
# the host uses Chromium's user-namespace sandbox).
for f in "$HOST_OUT"/*.so "$HOST_OUT"/*.so.* "$HOST_OUT"/*.pak "$HOST_OUT"/*.dat "$HOST_OUT"/*.bin "$HOST_OUT"/*.json; do
  if [ -f "$f" ]; then cp "$f" "$STAGE/"; fi
done
cp -r "$HOST_OUT/locales" "$STAGE/locales"
chmod 755 "$STAGE/web" "$STAGE/web-host-cef"
for f in libcef.so icudtl.dat resources.pak v8_context_snapshot.bin; do
  [ -f "$STAGE/$f" ] || { echo "install.sh: CEF runtime file $f missing in $HOST_OUT" >&2; exit 1; }
done

mv "$STAGE" "$LIB/$VER"
trap - EXIT INT TERM
ln -sfn "$VER" "$LIB/.current-new"
mv -T "$LIB/.current-new" "$LIB/current"
ln -sfn ../lib/web/current/web "$PREFIX/bin/.web-new"
mv -T "$PREFIX/bin/.web-new" "$PREFIX/bin/web"

# The menu entry. StartupWMClass is the app_id / WM_CLASS the shell's window sets (main.rs: "web").
# No Icon (web ships none). No MimeType / x-scheme-handler unless set-default-browser.sh added one.
APPS=${XDG_DATA_HOME:-$HOME/.local/share}/applications
mkdir -p "$APPS"
# set-default-browser.sh adds a MimeType line; keep it across reinstalls.
MIME_LINE=$(grep '^MimeType=' "$APPS/web.desktop" 2>/dev/null || true)
cat > "$APPS/.web-new.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=web
GenericName=Web Browser
Comment=Keyboard-driven web browser
Exec=$PREFIX/bin/web %u
Terminal=false
Categories=Network;WebBrowser;
StartupWMClass=web
EOF
if [ -n "$MIME_LINE" ]; then echo "$MIME_LINE" >> "$APPS/.web-new.desktop"; fi
if command -v desktop-file-validate >/dev/null 2>&1; then
  desktop-file-validate "$APPS/.web-new.desktop" || echo "install.sh: warning: desktop-file-validate complained" >&2
fi
mv -f "$APPS/.web-new.desktop" "$APPS/web.desktop"
if command -v update-desktop-database >/dev/null 2>&1; then
  update-desktop-database "$APPS" >/dev/null 2>&1 || true
fi

# Install bundled plugins and create the starter default profile if missing.
CONFIG=${XDG_CONFIG_HOME:-$HOME/.config}/web
"$HERE/plugins/install.sh" --dest "$CONFIG/lib"
if [ ! -e "$CONFIG/profiles/default/init.js" ]; then
  "$HERE/init-profile.sh" default
fi

# Keep the new version and the one before it; remove older ones.
for d in $(ls -1 "$LIB" | grep -E '^[0-9]{8}-' | sort -r | tail -n +3); do
  rm -rf "${LIB:?}/$d"
done

echo "install.sh: installed $VER -> $PREFIX/lib/web/current, $PREFIX/bin/web, $APPS/web.desktop"
case ":$PATH:" in *":$PREFIX/bin:"*) ;; *) echo "install.sh: note: $PREFIX/bin is not on PATH" >&2 ;; esac

# Chromium links some system libraries dynamically (NSS, NSPR, CUPS, ...). If any is missing the
# host exits with status 127 and the shell shows no page, so say so now.
if command -v ldd >/dev/null 2>&1; then
  MISSING=$(ldd "$LIB/$VER/web-host-cef" 2>/dev/null | sed -n 's/^[[:space:]]*\(.*\) => not found.*/\1/p')
  if [ -n "$MISSING" ]; then
    echo "install.sh: warning: web-host-cef cannot start, system libraries missing:" >&2
    echo "$MISSING" | sed 's/^/    /' >&2
    echo "  Install the packages that provide them (usually NSS, NSPR and CUPS: Gentoo dev-libs/nss" >&2
    echo "  dev-libs/nspr net-print/cups; Debian libnss3 libnspr4 libcups2; Fedora nss nspr cups-libs)." >&2
  fi
fi
