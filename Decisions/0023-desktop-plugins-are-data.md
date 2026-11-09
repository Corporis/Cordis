# 0023 — Desktop plugins are data, and the built-in ones are plugins

Status: accepted
Date: 2026-11-09
Settles: the plugin contract 0022 left open

## Context

The Mac app has three plugin interfaces, and they have drifted apart:

- `TetherPluginKit`, which Tmux, Files and Ports use. Its panels,
  settings and link previews are SwiftUI `AnyView`s, and every call into
  the host is a Swift closure. None of it can move to a Rust host.
- A web plugin host on the Mac, and another on Windows. Each has methods
  the other lacks, and only the Windows one keeps a plugin's storage
  across launches.

The GPUI host (`desktop/`) needs one contract that every plugin uses, the
built-in ones included.

## Decision

- **One contract: `desktop/plugin-api` (`tether-plugin`).** A plugin
  contributes only through extension points the contract names, and calls
  the host only through `Host` and `Lease`.
  - `Host`: run work, wait, ask to be redrawn, open a web address, keep
    strings.
  - `Lease`: the terminal's session — a command, a forwarded port.
  - The contract links no UI toolkit, no async runtime and not the SDK.
    `cargo tree` is the test.
- **The interface is data.** A plugin returns a `Panel` (`tether_ui::panel`)
  or Settings `Row`s, and the host draws them with the chrome's own
  components. What was clicked comes back as an event carrying the id the
  plugin gave. The host draws every plugin, so they all look like the app.
- **Built-in plugins are plugins.**
  - Each is a crate under `desktop/plugins/` that depends on the contract
    alone.
  - All are registered in one file, `desktop/src/builtins.rs`, which is
    the only place the host names one (`check.py` enforces it).
  - Each can be turned off in Settings ▸ Extensions like any other.
  - They are native Rust, compiled in: shipping code, not downloaded code.
- **Downloaded plugins stay web software** (law: web-plugin-host). When the
  web host arrives, a page will call the same `Host` through the capability
  gateway and send the same `Panel` as JSON. Serialization is added then,
  not before.
- **Extension points arrive with the plugin that uses them** (spec §22).
  - Ports needs only the inspector accessory, its panel, its settings, and
    `Host`/`Lease`.
  - Tmux brings commands, the wheel, terminal input and tab marks.
  - Files brings link actions, drops and previews.

## Consequences

- A plugin cannot draw anything the chrome lacks. A new kind of control is
  added to `tether-ui` once, for every plugin.
- Plugins' storage is kept, per plugin, in `Application Support/Tether/plugins.json`,
  together with which plugins are off. The Mac app's preferences are not
  migrated: the Mac app is being retired.
- Work a plugin starts runs on the host's session runtime. Its
  `Attachment` is called only on the UI thread, so a plugin keeps shared
  state behind its own lock and asks for a redraw.
