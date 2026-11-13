# Tether UI contract

Rules that the token sources do not already state. This file does not
restate their numbers. A figure here that disagrees with a source below is
stale.

External terminal apps inform hierarchy and interaction. They do not supply
tokens. The chrome is `tether-ui`, in a window GPUI owns (ADR 0022), on
macOS and Windows. It is the only app (ADR 0027).

## Authority

| What | Where |
| --- | --- |
| Window chrome law (icon-only, compact strip, alerts) | `.claude/notes/law.md`, `app-ui-chrome` |
| Mac workspace shape | `design/compact-zen/final/SPEC.md` |
| Metrics, spacing, radii, selection opacity, window size | `Chrome` in `crates/tether-ui/src/chrome.rs` |
| Colour roles | `crates/tether-ui` (the ink the chrome paints with) |
| Appearance, backdrop and terminal palette choices | `desktop/src/appearance.rs` |

The window minimum is `Chrome::WINDOW_MIN_WIDTH` and `WINDOW_MIN_HEIGHT`.
Release checks also look at 860×520 and 1100×700 windows.

`design/compact-zen/final/*.svg` are illustrations. Their palette and
status prose are not tokens. The app icon is not the accent colour.

Use the named role. A nearby literal is not a new token.

## Kept apart on purpose

macOS puts a new tab, a split, zoom and Zen in the menu bar and the command
menu. Windows passes a zero leading reserve: it does not copy traffic-light
offsets, AppKit titlebar hooks or a menu bar. Matching a Mac pixel is not the
acceptance test there.

Selection is the accent wash (`Chrome::SELECTION_OPACITY`). Accent means
selection or an action. Connected uses the success role. Warning and danger
are exceptional status. Selection is separate from keyboard focus.

Host search, the command field and host management rows keep their own
roles. Compact choosers stay on the compact roles. These rows stay separate.

The terminal is not wrapped in a rounded card. A dragged tab does not tear
off a window. The tab strip has no profile menu. Settings stay a separate
window.

The terminal palette is independent of chrome appearance. An opaque clear,
and glyph edges on a transparent background, are the terminal render tests.

`tether-ui` paints the chrome and leaves the terminal rect empty for
`tether-render`'s child surface, and a plugin rect empty for a web view.
It does not draw cells and it does not open the window; `desktop/` does.
Traffic lights stay the window's own. Menus, iCloud and Keychain are
`desktop/src/platform/`, which reaches the Apple services in `apple/`. The
`gpui` feature is how the chrome is painted; the default build does not
compile it.
