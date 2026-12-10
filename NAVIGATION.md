# Navigating web

web is driven from the keyboard, in the style of vim. This is the short guide; `:help` shows the
reference inside web, and [KEYS.md](KEYS.md) specifies every case.

## Modes

The status bar at the bottom shows the current mode.

- **NORMAL** (at start): keys control web. The page gets no keys except `Enter`.
- **INPUT**: every key goes to the page.

Press `i` to enter INPUT and `Esc` twice quickly to return to NORMAL. Focusing a text field yourself
switches to INPUT. The mouse always goes to the page.

## Keys in NORMAL

| Key | Effect |
|---|---|
| `j` / `k`, `Down` / `Up` | Scroll down / up |
| `Left` / `Right` | Scroll left / right |
| `Ctrl-d` / `Ctrl-u`, `PageDown` / `PageUp` | Scroll a page down / up |
| `gg` / `G`, `Home` / `End` | Top / bottom |
| `h` / `l` | Back / forward in history |
| `i` | INPUT mode |
| `gi` | Focus a text field and enter INPUT |
| `/`, then `n` / `N` | Search the page, next / previous match |
| `Esc` | Clear search highlights |
| `Enter` | Follow the focused link, or the one holding the search match |
| `y` | Copy the selection |
| `:` | Command line |
| `@:` / `@@` | Repeat the last command |

In INPUT, `Ctrl-e` edits the focused text field in your editor (set `web.settings.editor`, see
[SCRIPTING.md](SCRIPTING.md)).

## Command line

`Enter` runs, `Esc` cancels. A dimmed suggestion completes what you type: `Tab` / `Shift-Tab` cycle
through matches, `Right` accepts, `Delete` hides it. `Up` / `Down` recall earlier commands.

### Pages and buffers

| Command | Effect |
|---|---|
| `:go <url>` | Open an address (`https://` is assumed) |
| `:new [url]` | Open a new buffer (web's version of a tab) |
| `:ls` | List buffers and pick one |
| `:b <number or text>` | Switch buffer |
| `:bn` / `:bp` | Next / previous buffer |
| `:bd [number]` | Close a buffer |
| `:bufferAlternate` | Back to the previously shown buffer |
| `:bufferDescribe [text]` | Label the current buffer |
| `:refresh`, `:refresh hard` | Reload, or reload bypassing the cache |
| `:openExternal [url]` | Open in another browser |
| `:q` | Close the floating or help window, otherwise quit web |

### History, bookmarks and popups

| Command | Effect |
|---|---|
| `:historyBack` / `:historyFront` | Back / forward |
| `:historySearch [text]` | Search history |
| `:historyDelete [url]` | Remove a page from history |
| `:bookmarkAdd` | Bookmark this page |
| `:bookmarkSearch [text]` | Search bookmarks |
| `:bookmarkDelete [url]` | Remove a bookmark |
| `:popupOpen` / `:popupSearch` | Open a blocked popup |

### Other

| Command | Effect |
|---|---|
| `:notifications` | Notifications pages showed this session |
| `:messages` | Earlier status bar messages |
| `:yank` | Copy the selection |
| `:let @+ = @%` | Copy the page's address |
| `:forget-site [site]` | Delete a site's cookies and storage |
| `:set caret` / `:set nocaret` | Caret browsing (experimental) |
| `:source` | Reload your `init.js` |
| `:help` | The reference |

## Lists

History, bookmarks, buffers and the other lists work the same way: type to fuzzy-filter, move with
`Up` / `Down` or `Ctrl-p` / `Ctrl-n`, `Enter` to choose, `Esc` to close. `Ctrl-y` copies the selected
row. `Ctrl-d` deletes a history entry or bookmark after asking, or kills a buffer in `:ls` right away.

When a page asks for a file, web shows its own chooser as such a list: `Enter` opens a directory or
picks a file, `Tab` marks several, `Backspace` on an empty filter goes up.

## Your own keys

`yy` (copy the address) and `Ctrl-^` (previous buffer) are not built in. Add them to
`~/.config/web/profiles/default/init.js`:

```js
web.map("n", "yy", ":let @+ = @%<CR>");
web.map("n", "<C-^>", ":bufferAlternate<CR>");
```

See [SCRIPTING.md](SCRIPTING.md) for more.
