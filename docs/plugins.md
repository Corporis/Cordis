# Frontend extensions

Built-in extensions are compiled into the app. A plugin is a Rust crate under
`desktop/plugins/` that depends on `cordis-plugin` (`desktop/plugin-api`) and
nothing else of the host's (`Decisions/0023`). `desktop/plugins/tmux` is the
working example. `desktop/src/builtins.rs` registers the built-in ones and is
the one file that names them; `check.py` fails on any other.

Software installed after shipment is a different host. See [Web plugin host](#web-plugin-host).

A plugin is a `Plugin` with stable `Metadata`. It contributes only what the
contract names:

1. An `Accessory`: a symbol, and the name its tooltip and menu item use.
2. `attach(tab)`, called for a terminal tab, which returns an `Attachment`.
   The attachment supplies the inspector — a `Panel` the host draws, or,
   a canvas the plugin paints with GPUI (`cordis_plugin_draw::Canvas`) — its commands, a
   mark on the tab, and what it does with the wheel, links and dropped files.
   It releases everything in `close()`.
3. Rows in Settings ▸ Extensions (`settings`), and `commands` that appear in
   Settings → Key Bindings before connecting. The host namespaces command IDs
   by plugin and dispatches against the selected tab's current attachment.

A plugin calls the host only through `Host` (run work, keep strings, ask a
question, post a notice in the window or a notification to the system) and
what the tab hands it: a `Lease`, a `Surface`
and a `FileShelf`. It does not store credentials. The contract links no UI
toolkit, async runtime or SDK by default; `cargo tree` is the test.

A tab plugin kept beside the terminal is a button at the bottom right of the
window, next to Settings; one that opens a picker is an item on the tab's
menu. Both also have a submenu under Terminal. Inspectors go in the inspector
column, settings in Settings → Extensions. Turning a plugin off closes its
attachments before deactivation. Each built-in plugin's crate tests it
without a server.

# Key bindings (macOS)

Settings → Appearance → Tab Layout switches between the horizontal titlebar
and a vertical tab list on the left. The layout is saved across launches.
View → Toggle Tab Bar shows or hides the entire tab bar in either layout,
without closing any sessions. It has no default shortcut; Settings can give it one.
Visibility is saved locally and restored on the next launch in either layout.
Zen temporarily hides the bar without changing this preference.
Customize the shortcut under **Toggle Tab Bar** in Settings → Key Bindings.
The same **Toggle Tab Bar** command is available in the Cmd+Shift+O command menu,
whether the tab bar is currently shown or hidden.
Showing tabs from Zen Mode exits Zen Mode; opening a tab's accessory also
reveals a hidden tab bar so its popover has a visible anchor.

Settings → Key Bindings lists workspace and plugin commands, including commands
without a default shortcut. Search by command, group or shortcut, or toggle grouping
with the button beside the search field. Both controls stay visible while scrolling.
Each command has independent Primary and
Secondary shortcuts; either runs the same action. Click a slot and press a
combination of ⌃, ⌥, ⇧ and ⌘ with a key, or a function key.
macOS displays these modifier symbols throughout shortcut settings, menus and
tooltips. Search also accepts modifier names such as `ctrl`, `option` and `cmd`.
Esc cancels recording. Consecutive key sequences are not supported.

Changes apply immediately and persist locally across launches. With an iCloud-enabled
signed build, custom bindings sync through the existing iCloud account and **Sync Now**
action. Offline edits are queued; incoming changes update shortcuts and menus without
restarting. Clear a slot with
its × button; reset a modified row to restore its defaults. Duplicate bindings
are rejected across both slots and all known commands, including disabled plugins.
The menu shows the first assigned shortcut; the command palette shows both.

Closing a terminal checks its processes. An idle shell or ended session closes
without confirmation; foreground, background and stopped jobs prompt before
closing, with the process names and a warning about interrupted work. If the
process check fails, times out or cannot identify the remote terminal, closing
still asks and explains that the process state is unknown. Active file transfers
also require confirmation; a tmux attachment that only detaches does not.

The close-tab confirmation accepts Enter (including keypad Enter) or Cmd+W to
close the tab. Escape cancels. Holding a confirmation key does not count as a
second press; these shortcuts apply only while that confirmation is visible.

Sync stores one record per command in the private `CordisKeyBindings` zone
(`CordisKeyBinding`, with a `value` Bytes field). Both alternatives travel together.
Different commands merge independently; concurrent edits to the same command use
the later recorded modification time, with a stable revision identifier breaking ties.
Clearing a slot and restoring defaults are distinct: resets remain as records so an
offline device cannot resurrect an older assignment. A fresh installation uploads
no defaults. Existing local overrides migrate once into the first signed-in account;
an existing cloud revision of the same command takes precedence over a legacy
override without an edit time. Each Apple account keeps a separate offline cache.
Signing out switches to local settings; cloud settings never move to another account.
The first sync after upgrading reads the account in full, even when an older
app has already advanced the CloudKit change token past key binding records.

Concurrent edits to different commands can assign the same combination. Explicit
assignments take precedence over defaults, then the newer command revision wins.
The losing assignment is retained and shown in orange with a hover explanation,
but does not dispatch or appear as an active menu shortcut. Reassign or clear it
to resolve the conflict. Assignments for unavailable plugins are retained as well.

Ad-hoc builds remain local and show the existing iCloud-unavailable status. Real
sync needs the same developer team, container entitlement and provisioning setup
as host sync (`./scripts/cordis.sh --provision --team <TEAMID>`, then
`./scripts/cordis.sh --build-app --team <TEAMID>`). Development builds can create
the record type in the development database; deploy the new record type and its
field to the container's production schema before shipping an App Store build.
Validate on two devices signed into the same Apple account: edit different
commands offline, reconnect, clear/reset a binding, and verify both devices agree.

Assigned combinations take priority over terminal input in the workspace window.
Unbound Ctrl/Alt keys still reach the shell or remote editor. Sheets, Settings and
input-method composition retain their own keyboard handling. Plugin actions run
only when provided by the selected tab's current attachment or workspace. Native
text editing, file-list navigation and dialog confirmation keys keep their normal
context-specific behavior; this page configures workspace commands.

New Terminal defaults to Cmd+N (primary) and Cmd+T (secondary). These take
priority over terminal input in the workspace; personal overrides remain unchanged.
**Restore Tab** defaults to Cmd+Shift+T and is available in File, the command menu
and Key Bindings. Each press reopens the most recently closed terminal, selecting
its original host and restoring its name and position. The last 20 closed
terminals are remembered for the current app run; cancelling a password prompt
keeps the entry available. The action is disabled when history is empty.
Local shells reopen in their previous directory when it still exists. SSH uses
the usual authentication flow and opens a fresh shell. Closed processes and shell
scrollback cannot be recovered. tmux attachments reconnect to the previous session
if it still exists. Active transfers are not restarted. Quitting or switching
accounts clears this history.
Rename Terminal defaults to Cmd+R and renames the selected terminal
in its tab. Return or keypad Enter saves the name; Escape cancels.
Cmd+1 through Cmd+9 select tab N among the current host's tabs, as in every Mac
terminal. Ctrl+Cmd+1 through Ctrl+Cmd+9 switch to host N in the Host menu.
Alt+1 through Alt+4 choose tmux session N in the selected terminal; N counts one
list per host, so the same key names the same session in every tab. A session
another tab already shows is brought forward in that tab instead.
A terminal that reconnects, or arrives by Handoff, attaches again to the tmux
session it showed, if that session still exists under the same name and no other
tab shows it. A terminal detached before the drop stays a shell.
Common Unix Control keys, including Ctrl+N/T, and Alt+B/F/D remain available to the terminal.
Unassigned Control letters are sent unchanged as control input;
the shell or editor decides what they do, including when cursor-key mode changes.
The command palette, Quick Switch and host picker accept Ctrl+P/N as Up/Down.
On macOS, these popups and the tmux session/window picker also show Cmd+1 through
Cmd+9 beside their first nine available items. Pressing a number with Cmd immediately
activates that item; filtering or entering a submenu updates the numbers. Disabled
items are skipped. While a popup is open, these keys take priority over workspace
bindings; closing it restores the usual bindings.
Their search fields keep native Ctrl+B/F character movement and Ctrl+A/E
beginning/end movement. The file tree accepts Ctrl+P/N to select rows and
Ctrl+B/F as Left/Right to collapse/expand folders or move to their parent/first
child. Except for a popup's numbered shortcuts, custom workspace bindings still
take priority when explicitly assigned.

Common operations follow the focused control. Native text fields in the workspace,
Settings, sheets and popovers use GPUI text editing, with these additional Unix-style
aliases; no system-wide key binding preferences are changed:

| Operation | Keys |
| --- | --- |
| Character / line movement | Ctrl+B/F, Ctrl+A/E |
| Word movement / word selection | Alt+B/F, Alt+Shift+B/F |
| Character deletion | Ctrl+H/D, Backspace / Delete |
| Word deletion | Ctrl+W / Alt+Backspace backward, Alt+D forward |
| Delete to beginning / end | Ctrl+U / Ctrl+K |
| Yank deleted text / transpose characters | Ctrl+Y / Ctrl+T |
| Undo / redo | Ctrl+_ or Cmd+Z / Cmd+Shift+Z |
| Select text | Shift+arrows; Ctrl+Shift+B/F/A/E |
| Select all / cut / copy / paste | Cmd+A/X/C/V |
| Confirm / cancel | Return or Ctrl+M/J / Escape or Ctrl+G |
| Next / previous field | Tab or Ctrl+I / Shift+Tab |

Command, host, settings, file and session lists support Up/Down or Ctrl+P/N,
Page Up/Down or Alt+V/Ctrl+V, and Home/End or `Alt+<` / `Alt+>`. Selection stays within
available items; Shift+arrows remain available for native text or multi-row
selection. File and session trees also accept Ctrl+B/F as Left/Right. Return keeps
the control's existing action (for example, rename in the file list). Escape and
Ctrl+G cancel pickers; in a session submenu they first return to the parent level.

These are common single-key editing aliases, not a complete Emacs implementation:
there is no prefix-key sequence, universal argument or application-side mark ring.
Ctrl+U uses line-editing behavior. The terminal receives original Control/Alt input,
so history search (Ctrl+R), job control (Ctrl+C/D/Z), completion, marks and editor
commands remain the shell/editor's responsibility. Input-method composition and
shortcut recording keep their own keyboard handling. This settings page still
configures workspace commands; context-specific editing/list keys are defaults.

# Web plugin host

`desktop/core/src/web_plugins` installs web software beside the built-in
plugins. A package is a manifest plus HTML, CSS, and JavaScript. Install
registers contributions and does not run the page. Activation loads the
page in an isolated web view composed from `wry`: WebKit on a Mac and an
iPhone, WebView2 on Windows. Nothing else runs a page (`Decisions/0040`).
The page reaches the
app through the capability API (`storage.plugin`, `host.notice`,
`host.notify`, `host.ask`, `host.context`, `host.reconnect`, and the rest of
the methods `Bridge::call` answers in `desktop/core/src/web_plugins/gateway`). A compiled
plugin calls the same host through `Host`. The host shows the notice, posts
the notification and shows the dialog.

Cordis has two ways to tell the person something, and a plugin picks one:

- **In the app** — `host.notice {title, body?, activation?}` (`Host::notice`).
  A note at the top right of the window, drawn as the host's menus are and in
  the window's theme; it goes after six seconds or when dismissed. It needs
  no permission and is seen only while Cordis is on screen.
- **In the system** — `host.notify {id, title, body?, sound?, activation?}`
  (`Host::deliver_notification`). The platform's notification (Notification
  Center on a Mac), seen while Cordis is in the background too. It is for a
  `statusBar` plugin, needs the person's notification permission
  (`host.requestNotifications`), and answers with a
  `{type: "notificationResult", id, delivered}` event. Where there is no
  system notification yet (not a Mac), it answers `delivered: false`.

Neither is also the other: a notification is not doubled as a note. Clicking
either one opens the plugin and, when it carried an `activation`, sends the
plugin's background page `{type: "notificationActivation", token}`.
The host rejects native binaries, dynamic libraries, and install scripts.

Built-in plugins do not go through this host, and this host does not name
them. Settings → Extensions → Install accepts a package directory and copies it
into the app's Application Support at `Cordis/Plugins`.
The same section accepts a GitHub repository address and installs that
repository's latest release after the archive passes the same validation.
Installed manifests are discovered at launch. Their panels use the existing
workspace and command palette; enable/disable uses the same toggle as built-in
extensions. Uninstall closes every page and stream before removing the package.
A terminal connection is not required.
`cordis-desktop --install-plugin /absolute/package/directory` is the same
installation path for development.

The host also provides **Update…** on an installed extension,
including one that is disabled. Pick the replacement package directory. Its
manifest must name the same plugin id. The host validates a complete staged
copy before replacing the installed files, then reloads its pages and terminal
attachments without changing its position, enabled state or stored
preferences. Its network access becomes the addresses the new manifest
declares.

For development, the executable exposes the same package updater without
opening a window:

```bash
build/Cordis.app/Contents/MacOS/cordis-desktop --update-plugin publisher.plugin /absolute/package/directory
```

The command requires an existing installation. After a command-line update,
press **Reload** on the extension in Settings: it reads the installed package
from disk again and rebinds it the way **Update…** does, keeping its position,
enabled state and stored preferences, and allowing the addresses it declares.
Updates from Settings
reload it immediately. An invalid
replacement leaves the installed package intact. A failed publication restores
the old package; an interrupted publication is recovered during the next package
discovery. Package mutation and discovery share a filesystem lock. Updates
also recognize the UUID directory names an earlier host used. A staging
directory left by an installer that crashed is removed, once it is an hour
old, by the next mutation or discovery.

`--uninstall-plugin publisher.plugin` removes the package and, as Uninstall in
Settings does, the plugin's switch, stored strings and network grants. At
launch the desktop host also drops stored strings and grants whose plugin is
neither built in nor on disk. A package that is on disk but does not load
keeps them.

On the desktop host a plugin keeps at most 256 strings and 1 MiB of keys and
values together. `storage.plugin.set` past either answers `refused`; replacing
a value with one no longer is always accepted. A value that could not be
written to disk is not kept, and also answers `refused`.

The desktop host has no `document.read`. Nothing in it hands a page a document,
so a manifest that declares the permission is refused at install, and a page
that calls the method is told `unknown method`.

A desktop page's content security policy allows nothing but the package's own
files, and its top-level navigation, new windows and downloads are refused.
The policy refuses every frame loaded from a URL; `about:blank` and `srcdoc`
frames inherit it. On a Mac and an iPhone the web view also carries a WebKit
content rule list (`desktop/src/platform/apple_page_isolation.rs`), which blocks every `http`, `https`, `ws`, `wss` and `ftp`
load; the page's first navigation waits until the list is attached, and if it
does not compile no page loads. Before any page script runs the host also
removes the WebRTC constructors (`RTCPeerConnection` and its relatives) and
`WebTransport`, which neither governs, in the main frame and in `about:blank`
and `srcdoc` frames. That removal is not airtight: the empty window of a frame
whose URL the policy refused keeps the constructors, so a page can still reach
WebRTC through it, and a worker loaded from the package keeps `WebTransport`.

`host.copyText {text}`, `host.revealFile {path}` and `host.focus` act for the
person at the pointer. The desktop host accepts them from a panel that is on
screen, or within two seconds of a panel or command press it delivered to the
page, including a press on the list it draws for a background page. A
background page nobody pressed, a hidden panel and a panel nobody pressed get
`permissionDenied`. Copied text loses control characters other than newline
and tab. `host.revealFile` takes an absolute path with no `..` and answers null
whether or not a file is there.

`host.ask` shows the plugin's name under the title. A plugin has one question
up at a time; another asked meanwhile is answered as Cancel.

`cordis.context` is set before the page's own scripts run:
`{hostID, hostLabel, shellLabel, connected}` for the tab the page was opened
against, the same value `host.context` answers. A page opened against no tab,
such as a background page, has no `hostID`. When `cordis.reconnect()` resolves,
`cordis.context` becomes the context it resolved with; a refused reconnect
leaves it as it was.

A page hands the host a panel to draw with `panel.set`
`{toolbar?, rows?, empty?}`: `toolbar` and each row are lists of items, leading
to trailing, and `empty` is `{title, symbol}`. Items are
`{type:"text", text, style?: "body"|"mono"|"subtle", press?, help?}`,
`{type:"symbol", name, tone?: "secondary"|"success"|"warning"|"danger", help?}`,
`{type:"dot", color, help?}` (a round mark in a `0xRRGGBB` colour of the
plugin's), `{type:"button", id, symbol, help?, enabled?}`,
`{type:"header", text}`, `{type:"divider"}`, `{type:"busy"}`,
`{type:"spacer"}` and `{type:"indent"}`, which leads a row one level in, as
an outline's child under the row it belongs to. Symbols are SF Symbol names. A row with pressable text is
pressed anywhere on it. At most 12 toolbar items, 256 rows and 16 items a row;
text is at most 1024 characters with no control characters, ids at most 128.
Anything else refuses the whole panel as `malformed`. A press arrives as
`{type: "panel", id}`.

This is how a plugin should show a list: the host draws it as it draws its
own panels, so it looks like the rest of Cordis and follows it when that
changes. A page that draws its own view is for what the list cannot say.

A `statusBar` contribution starts one background page while the plugin is enabled.
That page can call `host.status` with `{label, segments: [{color, weight}]}`.
Colours are `0xRRGGBB` integers; weights are finite nonnegative numbers. Cordis
paints the ribbon and opens the plugin panel when it is clicked. A saturated
colour breathes, and the tab mark of that same colour breathes on the same
clock. Gray stays still. Background pages have `cordis.background === true`;
visible panels have it false. A background page is in no window: its web view
is taken out of the window once made, so nothing it does is tied to a display,
and it runs as before — its scripts, calls and replies.

When the background page has sent `panel.set` and the manifest has no
`standaloneStatusPanel`, clicking the ribbon opens that panel as a menu above
the status bar, its left edge on the ribbon. It is the host picker's menu
(`cordis_ui_gpui::menu`, drawn by `MenuView`): the same frame, rows, dots, labels,
hairlines and footer, with the panel's rows as the menu's rows and its toolbar
as the footer of icon buttons. It is as tall as its rows, up to sixteen, and
then scrolls. Its presses go to the background page and count as the person at the pointer for
the next two seconds (`host.focus`, `host.copyText`, `host.revealFile`). The
page may close it with `host.dismissPanel`. A notification it posted that is
clicked opens the popup and reaches the background page as
`notificationActivation`.

A panel can call `host.focus` with
`{target?: {host, terminal}, directory?: string, url?: string}`. When `target`
names a tty, the host selects that Cordis tab, or the Terminal.app tab on this
machine with the same tty. A directory is used only when no tty was named, and
only to select a Cordis tab already in that directory. `url` opens an editor
scheme (`vscode`, `vscode-insiders`, `cursor`, `windsurf`, `zed`, `jetbrains`). A `file` URL is
not opened. The result is `{focused: "tab" | "url" | "none"}`.

A plugin declaring `network` can also declare `networkURLs`: an exact list of
endpoints it reads. `network.stream` takes `{url}` and returns `{stream}` after consent.
`cordis.onEvent` receives `{stream, type: "data", payload: {event, data}}`, or
`type: "end" | "error"`. `network.closeStream` takes `{stream}`. There is one
stream per activation, bounded to 2 MiB per event; HTTP redirects, cookies,
credentials and direct page network traffic are blocked. HTTPS is supported;
plain HTTP is limited to literal loopback. Disabling the plugin, closing its
panel, or uninstalling cancels its subscriptions. Network parsing runs off the
main actor. Plugins own reconnection policy.

Two more permissions widen what a page may do, and are declared the same way:

- `network.write` (with `network`): `network.post` and `network.put` send a
  JSON object `body` to one of the `networkURLs`.
- `companion` (with `settingsURL`): `host.ensureCompanion` starts the service
  of the app that opens `settingsURL`, and `host.settingsSnapshot` reads the
  settings that app publishes. On macOS, the app names the plugin's id in its
  `Info.plist` (`CordisCompanionPlugin`). On Windows, the registered protocol
  handler (for example `Example.exe`) publishes `Example.cordis.json` beside
  it with `plugin`, an optional `executable` file name in the same folder,
  and `settingsFields`, the list of public keys it exposes. The public JSON
  object goes in `Example.cordis-settings.json` beside the handler. Cordis
  invokes the declared service executable with the argument `ensure`.
- `devices.notify`: `host.notifyDevices {id, title, body?, target?}` sends a
  notification to the person's other devices — an iPhone with Cordis signed
  in to the same Apple ID — through their own iCloud. `target` is a terminal
  as `host.focus` names one (`{host, terminal}`); a tap on the iPhone opens
  it: a terminal there already on it, else a new one on the saved host of
  that name, where tmux selects the tty's pane. For a machine the phone has
  no host for, it is the terminal itself, continued from the Mac that sent
  the notice while that Mac offers its terminals (`Decisions/0042`); when it
  does not, the tap says so. Without a target the tap opens Cordis. It answers
  `{type: "notificationResult", id, delivered}`: delivered once it is handed
  to iCloud to send, never whether a device showed it. Six a minute per
  page at most; past that the call answers `tooMany`. Only a Mac sends;
  elsewhere it answers `delivered: false`.

`settingsURL` is an address with the package's own scheme
(`example-app://settings`); `http`, `file` and other system schemes are
refused at install. Alone it is **Open Settings** in Settings and
`host.openSettings`. A call the manifest did not declare answers
`permissionDenied`; one the person revoked answers `consentDenied`.

Installing a package is consent to what its manifest declares — the exact
addresses, writing to them when it asks, and its companion app:
Install, Install Latest Release, Update…, Reload, `--install-plugin` and
`--update-plugin` all allow them, and drop any the package no longer
declares. **Network Access** under the extension lists each address with
what it allows. Nothing else is allowed, and nothing asks again. The allowed
addresses are kept in the plugin library and shared by all background pages
and panels. `network.*` goes through the system's curl, on a Mac and Windows;
an iPhone has none, and answers `unavailable`. Reconnection, disabling and re-enabling, and app relaunch never
prompt and never re-allow: **Revoke…** under Network Access withdraws them
until **Allow…** or the next install, update or reload. A request outside the
allowed addresses is rejected without opening a dialog. Uninstall removes them.
A window already open keeps its own copy of what is allowed, so after a
command-line install or update, Reload the extension there.

Nervi is a complete example in its repository at `surfaces/cordis`: a ribbon,
tab marks and a list over the ribbon, all drawn by Cordis from a background
page. Its manifest declares `network` and `network.write` for
`http://127.0.0.1:17890/v1/stream?surface=cordis`, and `companion` with
`settingsURL` `nervi://settings`, so it can start the Nervi app's hub and read
the settings that app publishes. Installing that directory allows all of it.
The web host names no package; it installs no executable, and starts a
companion's only for a package that declared it.

# Using tmux

Open a local shell or connect to a host. On a Mac, the tmux button at the bottom right, beside Files, opens the session list in the inspector. Choosing a session leaves that list open.
The machine running that shell must have `tmux` on its command path. Select an existing
session or name a new one. The session is attached in that same terminal: tmux draws
its own windows, panes and status line. The plugin does not replace the terminal.
Session and window rows keep their positions across refreshes and renames. New
rows are appended; ended sessions and windows are removed.

The picker and the Terminal menu create windows, split the current pane and zoom it.
Window and session menus rename or end them. Detach, or the shell row, leaves tmux
and returns to the prompt. Choosing the session this terminal is already in stays there.
The wheel on that client is given to tmux, so tmux's own history moves and the
status line stays where it is. The next key returns to the live prompt.
Closing the tab detaches only. Ending remote tasks is a separate confirmed action.
Missing tmux, rejected commands and connection errors are shown in the picker.
Ordinary SSH remains available when tmux is disabled. Default remote socket only.

# Verification

The commands, and the compilers they are pinned to, are in [commit checks](commit-checks.md)
and the [README](../README.md#building);
`python scripts/check.py` runs every check this host can.

To see the chrome without a window or this Mac's hosts, use
`./scripts/cordis.sh --snapshot <dir>` (sample hosts; `CORDIS_SNAPSHOT_LIBRARY`
points it at a copy of a library instead).

## Tab indicators

A built-in plugin answers `tab_indicator(target)` for each terminal target. An
installed web plugin declares a `tabIndicator` contribution, which gives it a
background page while enabled, and calls `cordis.call('host.tabIndicators', items)`
with a complete replacement array:

```js
[{target: {host: 'studio.local', terminal: '/dev/ttys001'},
  color: 0x0A84FF, label: 'Building'}]
```

`host` is the machine as Cordis names it, lowercased: this Mac's
`<LocalHostName>.local` for a local shell, and for a remote one the
`~/.ssh/config` Host it was opened with — the saved host's label, else its
address — never the far side's own `hostname`. `terminal` is the shell's
controlling TTY device path. The app reuses its local producer's TTY
or its existing remote TTY discovery. If identity cannot be established, no mark
is shown; task titles and working directories are never used for matching.

The host draws one circle in the tab icon's place, in horizontal and vertical
tab bars. The terminal glyph is not drawn beside it. The label is a tooltip
and accessibility description. The circle uses the reported colour and, when
that colour is saturated, the same pulse as the status ribbon. A split
workspace shows the mark for its focused terminal. Disabled plugins contribute
nothing. Between plugins, registration order wins; each plugin must resolve its
own domain priority before reporting. An empty array clears that session's
marks. Unloading a session clears only its own marks; closing a panel does not
erase a background page's set.

A mark belongs to a terminal, not to a tab. The host asks for it over the
pane's own tty and the ttys its attachment reports through `shown_terminals`
(`desktop/src/plugin_host/routing.rs`). tmux reports the panes of the session
its shell is a client of, so a job in a pane marks the tab in front of it.
Neither plugin names the other, and no surface selects between jobs: that is
the reporting plugin's.

The RPC requires the contribution and accepts at most 512 unique terminal targets,
24-bit integer colors and nonempty labels of at most 256 characters. Invalid updates
are rejected atomically. Connection loss is the plugin's responsibility: clear its
marks rather than leaving an apparently live indicator. No shell input, task
control or arbitrary native code is exposed by this capability. Existing running
shells need no restart: producers can report hostname and TTY with their next event.
