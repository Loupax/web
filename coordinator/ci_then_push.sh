#!/bin/bash
# Wait for the newest main CI run; push local tracking commits (and install) ONLY if it succeeded.
# usage: coordinator/ci_then_push.sh [--install web|none]   (default: none)
INSTALL=none
[ "${1:-}" = --install ] && INSTALL=${2:-none}
cd "$(dirname "$0")/.." || exit 2
id=$(gh run list --branch main --limit 1 --json databaseId -q '.[0].databaseId')
timeout 2700 gh run watch "$id" --exit-status >/dev/null 2>&1
res=$(gh run view "$id" --json headSha,conclusion -q '"\(.headSha[0:7]) \(.conclusion)"')
echo "main CI: $res"
case "$res" in
  *" success") ;;
  *) echo "NOT pushing, NOT installing: main CI is not green"; exit 1 ;;
esac
git fetch -q origin && git rebase -q origin/main || { echo "rebase onto origin/main FAILED"; exit 1; }
git push -q origin main || { sleep 15; git fetch -q origin && git rebase -q origin/main && git push -q origin main; } || { echo "PUSH FAILED twice (local commits kept)"; exit 1; }
git log --oneline -1 origin/main
[ "$INSTALL" = web ] || exit 0
# prefer our own CEF with proprietary codecs when it has been built (never committed)
if [ -d "$HOME/.cache/web-cef-build/dist" ]; then
  export CEF_PATH=$HOME/.cache/web-cef-build/dist
elif [ ! -d "$HOME/.cache/web-spike/cef" ]; then
  echo "not the user's machine: skipping install"; exit 0
fi
set -o pipefail
timeout 3000 ./install.sh 2>&1 | tail -2
