# codey

A terminal for Claude Code sessions: browser-style tabs that come back after a restart.

- Every tab is a Claude Code session. On start, codey reopens the tabs it had, resuming each session with `claude --resume <id>` in its folder.
- Closing the window keeps the tabs. `/exit` (a clean exit) or Ctrl+Shift+W closes a tab.
- If Claude ends any other way (crash, killed), the tab stays with a note; Ctrl+Shift+R restarts the session. Such tabs are still saved.
- Tab titles are session names. A spinner shows while Claude works; a tab that finishes while you look elsewhere is marked for attention.
- `/clear` and `/resume` are followed: the tab keeps whatever session it shows.
- Shutdown-safe: saving stops when logind announces a shutdown (`PrepareForShutdown`), and tabs are never dropped while systemd is stopping.
- A session that is already running somewhere else (another terminal) is never resumed a second time: its tab shows a note instead, and Ctrl+Shift+R starts it once you've closed the other one. `codey --session` refuses such sessions too.
- Claude runs through an interactive `$SHELL -ic`, so PATH (nvm) and the rest of your shell setup apply even when codey starts from the desktop. Claude Code session variables inherited by codey itself are dropped.

Session data comes from Claude Code's own `~/.claude/sessions/<pid>.json` files (internal, not a documented API).

## Keys

| Key | Action |
|---|---|
| Ctrl+Shift+T | New session in the current tab's folder |
| Ctrl+Shift+W | Close tab |
| Ctrl+Shift+R | Restart an ended session |
| Ctrl+Shift+C / V | Copy / paste |
| Shift+Enter | Newline in the Claude prompt |
| Ctrl+PgUp/PgDn, Alt+1..9 | Switch tabs |
| Ctrl+= / Ctrl+- / Ctrl+0 | Zoom |

## Files

- State: `~/.local/state/codey/tabs.json`
- History: `~/.local/state/codey/history/<unix-time>.json`, the previous state each time the number of tabs drops (last 30). Copy one over `tabs.json` while codey is closed to get those tabs back.
- Config (optional): `~/.config/codey/config.json`

```json
{ "font": "Monospace 11", "claude_args": ["--enable-auto-mode"], "scrollback_lines": 100000 }
```

`claude_args` are used for new tabs; restored tabs reuse the flags their session was started with.

## Build

Needs `libgtk-4-dev libadwaita-1-dev libvte-2.91-gtk4-dev`.

```
cargo install --path .
cp codey.desktop ~/.local/share/applications/
```

## GNOME Shell extension

`gnome-extension/` is a top-bar menu (`codey@rlunder`, GNOME 50): open tabs with a "working…" mark, recent sessions (newest first, titled by `/rename` name or Claude's own title, marked "open in another terminal" if running outside codey; clicking those switches to that window instead of opening a second copy), New session, Show codey. The panel icon shows how many sessions are working. It shells out to `codey --list-json`, `codey --session <id>` and `codey --new`, so all logic lives in codey.

Install once, then log in again (Wayland only scans for new extensions at login):

```
ln -s ~/repos-private/codey/gnome-extension ~/.local/share/gnome-shell/extensions/codey@rlunder
gnome-extensions enable codey@rlunder
```

After that, `gnome-extension/tools/deploy.sh` hot-reloads changes to `src/` without a logout. Changes to `extension.js` or `metadata.json` still need a login. Test in a nested shell with `dbus-run-session -- gnome-shell --devkit --wayland`.
