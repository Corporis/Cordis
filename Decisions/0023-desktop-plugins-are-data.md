# 0023 — Desktop plugins are data, and the built-in ones are plugins

Status: accepted
Date: 2026-11-09
Settles: the plugin contract 0022 left open
Amended 2026-12-18 by 0040: a page runs only in the platform's web view;
the headless runner is gone, and the iPhone hosts pages too.
Amended 2026-11-29: there are no toolkit features. The contract
(`cordis-plugin`) is data and links no toolkit; what was its `draw` feature
is `cordis-plugin-draw`, which a painting plugin and the host use.

## Context

The Mac app has three plugin interfaces, and they have drifted apart:

- `CordisPluginKit`, which Tmux, Files and Ports use. Its panels,
  settings and link previews are SwiftUI `AnyView`s, and every call into
  the host is a Swift closure. None of it can move to a Rust host.
- A web plugin host on the Mac, and another on Windows. Each has methods
  the other lacks, and only the Windows one keeps a plugin's storage
  across launches.

The GPUI host (`desktop/`) needs one contract that every plugin uses, the
built-in ones included.

## Decision

- **One contract: `desktop/plugin-api` (`cordis-plugin`).** A plugin
  contributes only through extension points the contract names, and calls
  the host only through `Host`, and through what each terminal it is
  attached to hands it (`Tab`): a `Lease`, a `Surface` and a `FileShelf`.
  - `Host`: run work, wait, ask to be redrawn, open a web address or a
    package's settings window, bring a terminal or an editor forward, keep
    strings, ask a question, post a notice or a Notification Center
    notification (and ask leave to), reach a package's companion service,
    dismiss its panel, copy text, reveal a file, and say whether a network
    address was granted.
  - `Lease`: the terminal's session — its id, a command, a forwarded port
    and stopping it.
  - `Surface`: the terminal itself — its tty and directory, whether its
    program wants the pointer, a reconnect, a line to run, the wheel given
    to the program or to the history, and focusing it or showing and
    dismissing the plugin's inspector.
  - `FileShelf`: the files where that shell runs — home, list, stat, make a
    directory, save to Downloads, upload, read for a preview, and, where the
    host edits, open in an editor.
  - The contract links no UI toolkit, no async runtime and not the SDK.
    `cargo tree` is the test.
- **Two inspector paths, side by side.** The data path is unchanged: a
  plugin returns a `Panel` (`cordis_ui::panel`) or Settings `Row`s, and the
  host draws them with the chrome's own components. What was clicked comes
  back as an event carrying the id the plugin gave. A plugin may instead
  paint its own inspector. That path is `Attachment::canvas`, behind the
  `draw` feature of `cordis-plugin`, so the default contract still links no
  UI toolkit. The host mounts one path in the inspector column. Ports and
  Tmux stay on the data path. Files paints its own.
- **Built-in plugins are plugins.**
  - Each is a crate under `desktop/plugins/` that depends on the contract
    alone.
  - All are registered in one file, `desktop/src/builtins.rs`, which is
    the only place the host names one (`check.py` enforces it).
  - Each can be turned off in Settings ▸ Extensions like any other.
  - They are native Rust, compiled in: shipping code, not downloaded code.
- **Downloaded plugins stay web software** (law: web-plugin-host). A
  package installed after shipment is a manifest plus HTML, CSS and
  JavaScript. The desktop host copies it into Application Support
  `Cordis/Plugins`, discovers it at launch and registers it through this
  same contract. The desktop app shows that page in a web view, composed
  from `wry`, in the inspector column. The page calls the host only through
  the capability API. It loads no native code and has no network of its own.
  Only the platform's web view runs a page (0040): WebKit on a Mac and an
  iPhone, WebView2 on Windows. Native binaries, libraries and install scripts are refused.
  The macOS desktop host also supports consented network streams, status
  ribbons, tab marks and Notification Center delivery. A status contribution
  sits beside the host picker; `standaloneStatusPanel` opens its page above
  that ribbon without requiring a terminal or taking an inspector column.
  The panel shares the background page's snapshot and subscriptions, so
  opening it does not start another hub client or notification stream.
- **Extension points arrive with the plugin that uses them** (spec §22).
  - Ports needs only the inspector accessory, its panel, its settings, and
    `Host`/`Lease`.
  - Tmux brings commands, the wheel, terminal input and tab marks.
  - Files brings link actions, drops and previews.

## Consequences

- On the data path, a plugin cannot draw anything the chrome lacks. A new
  kind of control is added to `cordis-ui` once, for every data plugin.
  A plugin that paints uses the `draw` feature and draws in the inspector
  column itself. The host mounts that canvas; it does not downcast to the
  plugin's own view.
- Plugins' storage is kept, per plugin, in `Application Support/Cordis/plugins.json`,
  together with which plugins are off. On its first launch, the desktop
  host inherits the SwiftUI host's plugin switches, storage and applicable
  network grants; an existing desktop profile takes precedence.
- Work a plugin starts runs on the host's session runtime. Its
  `Attachment` is called only on the UI thread, so a plugin keeps shared
  state behind its own lock and asks for a redraw.
- A package installed after shipment is registered after the built-in
  plugins. Its panel page runs while shown; a status or tab-indicator
  contribution also keeps a background page alive while enabled, out of any
  window. The commit gate compiles no web view; the desktop app compiles it
  on a Mac, an iPhone and Windows.
