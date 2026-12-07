#!/usr/bin/env bash
# Clean dark terminal + Vim launcher for web's Ctrl-e (:fieldEdit) demo.
set -euo pipefail
FILE="${1:?missing file}"

exec xterm \
  -title "vim — editing web text field" \
  -fa "JetBrains Mono" \
  -fs 13 \
  -bg "#161821" \
  -fg "#e6edf3" \
  -cr "#78c8ff" \
  +sb \
  -b 16 \
  -e vim -u NONE \
    -c "set nocompatible number ruler laststatus=2 noswapfile nobackup t_Co=256" \
    -c "set statusline=\ VIM\ ·\ Ctrl-e\ field\ edit\ \ %t\ %=%l:%c\ " \
    -c "highlight StatusLine ctermbg=39 ctermfg=16 cterm=bold" \
    -c "highlight LineNr ctermfg=242" \
    -c "syntax on" \
    "$FILE"
