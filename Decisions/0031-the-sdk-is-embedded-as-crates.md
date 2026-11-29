# 0031 — The SDK is embedded as crates, and its view is GPUI's

Status: accepted
Date: 2026-11-23
Amends: 0027 (`tether-ffi`, the Swift facade, the spec's mirror)

## Context

0027 left two things waiting on an outside consumer. `tether-ffi` stayed as
a plain Rust facade for the types the desktop used, and the Swift facade was
to be designed again with `molab-apple`, the consumer that mirrored the spec
byte-for-byte. `molab-apple` is gone.

Without a binding, `tether-ffi` was a second public API laid over
`tether-core`. It had its own `Session` wrapping the core's
`TerminalSession`, its own errors, frames, input, links, routes and
transfers, and the core's own versions of most of them beside it. A
consumer had two ways to hold one session, and a change had two places to go.

The terminal view could not be embedded. `desktop/src/canvas.rs` was
`impl Render for Desktop`. One terminal's child surface, grid, input, IME,
pointer, selection, links and wheel were the desktop's own code, keyed by its
pane ids. Another GPUI program could not show a Tether terminal without
copying it.

## Decision

**An application embeds Tether as two crates.**

- **`tether-core` is the one public API.** It has one `TerminalSession`,
  with its leases (`Connection`, `Forwards`), its files (`RemoteFiles`), its
  history archive, `TetherError` and the frontend contract (`ScreenFrame`,
  `FrameUpdate`, `Input`, `Link`). Each of these is one type, not a facade
  over another. `tether-ffi` is deleted.
- **`tether-view` is the view.** Without features it draws a session's frames
  with `tether-render` (`RenderSurface`, `frame_of`) and links no toolkit.
  With `gpui`, `TerminalView` is one terminal that a GPUI program places in its
  own layout:
  - The view owns its child surface, grid, input, IME, selection, scrolling
    and links.
  - It tells its host what happened through one event type, `TerminalEvent`.
  - It asks the host only where the host must answer at once: a wheel claim,
    and where the host draws over it.
  - The host's key bindings win through GPUI's capture phase, not through a
    hook.
  - It names no plugin, chrome, preference or platform service.
- **The desktop is one of its consumers.** It holds one
  `Entity<TerminalView>` per pane and keeps only the workspace: splits,
  dividers, the drop-to-split preview, and the plugin host fed from the view's
  events.
- **The spec is this repository's alone.** It is no longer mirrored.
  Sections 3, 7, 13, 21 and 27 describe the crates, not a binding.

## Consequences

- `crates/tether-view/examples/embed.rs` is a whole GPUI program with a local
  shell in one `TerminalView`, built by the gate. It is the spec's §27
  criterion as code.
- `check.py` keeps the edges:
  - `tether-core` and `tether-render` link no GPUI.
  - `tether-view` links GPUI only with `gpui`.
  - `tether-view` reaches no `tether-ui`, `tether-plugin` or
    `tether-desktop`.
- A small helper that finds GPUI's AppKit content view exists in both the
  view's and the desktop's platform modules. Sharing it would make one depend
  on the other in the wrong direction.

## Not yet

- A published release of the crates, and a stability policy for their API.
- The Windows child surface (0022): `ChildSurface` on Windows is still the
  stand-in, so the view draws nothing there.
- A Swift or other non-Rust consumer. One would choose its own binding over
  `tether-core`; nothing here waits for it.
