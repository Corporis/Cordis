# Splits

A tab holds a split tree (`desktop/core/src/split.rs`). Each leaf is one terminal,
with its own session, history and plugin attachments. A branch holds two
children, left then right or top then bottom, and the first child's share.
The tree is a value: every change returns a new one.

Split Left, Split Right, Split Up and Split Down place a new shell beside the
focused terminal within the current tab. Each pane can be split again. The new
shell receives focus. Splitting opens the focused pane's host; it does not
clone a running program. Closing a pane folds its branch
without closing its neighbours. Join All Splits is the way back to one pane.
Layouts are saved and restored with the workspace, and contain no passwords.

The commands are in the Terminal menu, the command palette and the tab's menu.
Right-clicking a background tab splits that tab's focused terminal. Split Right
keeps ⌘\ and Split Down keeps ⇧⌘\; Left and Up can be assigned in Key
Bindings.

Host switching affects the focused pane. Files, plugin commands and connection
status follow pane focus. Closing a tab checks all panes and asks once about
running work.

Interactive QA should cover high DPI, Chinese text, selection, mouse
reporting, divider dragging and dialogs across several panes.
