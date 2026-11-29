# Terminal controls

Copy (⌘C) and Paste (⌘V) are workspace commands, changed like any other in
**Settings → Key Bindings**. Drag across terminal text to select it.

Font families can be selected from installed fonts in **Settings → Appearance**.
A separate CJK / wide-character family controls Chinese and other wide glyphs;
missing glyphs continue through system fallback. Font changes apply immediately
and persist. Font size is in the same page and persists across launches.

Multi-line pastes always ask for confirmation. Single-line pastes ask at 4096
UTF-16 code units by default; the threshold is configurable. Cancel sends nothing.
The clipboard payload is captured before asking, then sent as a semantic paste
so the terminal engine can honor bracketed-paste mode.

The status bar distinguishes `Exited (0)`, other exit codes, `Closed`, and
`Connection lost`. Hovering a connection failure exposes its cause. Final output
remains visible and copyable after exit.

Files follows the active tmux pane's working directory while
the browser is visible, checking once per second. Pane and window switches made
through tmux's own controls are included. Manual browsing stays put until the
terminal reports a different directory; the Shell control returns to the current
pane immediately.

Links work as in VS Code's terminal on macOS. A program's `OSC 8` hyperlink, a
printed web address and a printed path are found the same way and shown the
same way: the pointer over one underlines all of it, on every row it is drawn
on, and resting there says "Open Link (⌘-click)". Holding ⌘ turns the pointer
into a hand. ⌘-click opens it — a web page in the browser, a path with the
tab's plugins — and is Tether's even while a program has the mouse; a plain
click goes to the program. Cells a program marked with one `OSC 8` id are one
link wherever they are drawn, as when a full-screen program reopens a link on
each row it draws.

Printed file paths resolve relative to the pane containing the link, including
inactive panes. Cmd-click on macOS previews the file; its context menu offers
Quick Look, Show in Files, Edit, and Download…. A folder downloads with its
contents. Edit opens a local copy with the default app and writes saved changes
back to the host.

## Verification

The commands are in [CLAUDE.md](../CLAUDE.md#working-here).

Manual checks: remap and restore each shortcut; zoom without inserting a stray
character at the prompt; copy forward and backward selections including CJK and
combining characters; cancel and accept a multi-line paste; switch tabs while a
paste confirmation is open; run `exit 0` and `exit 7`; disconnect an SSH transport.

### Native terminal presentation

Appearance settings separate terminal light/dark appearance from ANSI color
style. Soft is the app default; Classic preserves the original colors. Named ANSI
slots keep their meaning, and explicit RGB output is untouched. The palette
used for the selected tab, terminal background and remote color-query responses
is the same. Soft Light's dim gray was adjusted to meet the text contrast floor.

Terminal padding is adjustable from 0 to 40 points and defaults to 16.
Changing it refits the PTY and updates input/selection geometry. Font choices
and sizes remain the person's own preferences, with the system monospace face
as the default.
