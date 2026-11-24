# codey

A terminal for Claude Code sessions: browser-style tabs that come back after a restart.

- Every tab is a Claude Code session or a shell. On start, codey reopens the tabs it had, resuming each Claude session with `claude --resume <id>` in its folder.
- Closing the window keeps the tabs; closing a tab (or exiting its shell) removes it.
- Tab titles are session names. A spinner shows while Claude works; a tab that finishes while you look elsewhere is marked for attention.
- `/clear` and `/resume` are followed: the tab keeps whatever session it shows. After `/exit` the tab is a shell in that folder (once Claude has been gone for 5 s).
- Shutdown-safe: saving stops when logind announces a shutdown (`PrepareForShutdown`), and a tab is never turned into a shell while systemd is stopping, so a reboot can't save your Claude tabs as shells.
- Tabs run through an interactive `$SHELL`, so PATH and the rest of your shell setup apply even when codey starts from the desktop.

Session data comes from Claude Code's own `~/.claude/sessions/<pid>.json` files (internal, not a documented API).

## Keys

| Key | Action |
|---|---|
| Ctrl+Shift+T | New Claude tab in the current tab's folder |
| Ctrl+Shift+Enter | New shell tab in the current tab's folder |
| Ctrl+Shift+W | Close tab |
| Ctrl+Shift+C / V | Copy / paste |
| Shift+Enter | Newline in the Claude prompt |
| Ctrl+PgUp/PgDn, Alt+1..9 | Switch tabs |
| Ctrl+= / Ctrl+- / Ctrl+0 | Zoom |

## Files

- State: `~/.local/state/codey/tabs.json`
- History: `~/.local/state/codey/history/<unix-time>.json`, the previous state each time the number of Claude tabs drops (last 30). Copy one over `tabs.json` while codey is closed to get those tabs back.
- Config (optional): `~/.config/codey/config.json`

```json
{ "font": "Monospace 11", "claude_args": ["--enable-auto-mode"], "scrollback_lines": 100000 }
```

`claude_args` are used for new Claude tabs; restored tabs reuse the flags their session was started with.

## Build

Needs `libgtk-4-dev libadwaita-1-dev libvte-2.91-gtk4-dev`.

```
cargo install --path .
cp codey.desktop ~/.local/share/applications/
```
