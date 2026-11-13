# Frontend extensions

Built-in extensions are compiled into the app. A plugin is an independent
Swift package depending on `TetherPluginKit`; import `TetherUI` for a terminal
surface and for the window's chrome vocabulary (`Theme`, `UIStyle`,
`ChromeButtonStyle`), so what a plugin draws matches what the window draws.
Built-in plugins live in `app/Plugins/`; `app/Plugins/Tmux` is the working
example, and the app reaches it only through the kit.

Software installed after shipment is a different host. See [Web plugin host](#web-plugin-host).

A plugin takes one of two shapes.

**A workspace plugin** is a tab of its own.

1. Implement `TetherPlugin` with a stable `PluginMetadata.id`, lifecycle methods,
   `launch(in:)` and optional `settings()`.
2. Implement `PluginWorkspace`: a UUID, title/subtitle/icon, content, inspector,
   commands and idempotent `close()`. Keep observable workspace state in your module.
3. Use `PluginContext.openWorkspace` to give the host ownership of a new tab.
   Use its connection for SDK operations and its reconnect closure when fresh
   authentication is required. Do not store credentials.

**A tab plugin** lives inside a terminal tab the person already has.

1. Implement `TabPlugin`: a `TabAccessory` (a symbol, and the name its tooltip
   and menu item use) and `attach(to:)`, called once per tab the first time
   the accessory opens there.
2. Return a `TabAttachment`. It reports whether it stands in for the shell, the
   subtitle beside the tab's name, whether it is disconnected, a note for the
   close confirmation, and its commands. It supplies content, an inspector and
   what opens behind the accessory, and it releases everything in `close()`.
3. Use `TabContext` for what only the host can do: focus the tab, dismiss the
   accessory, present a sheet, read another plugin's status mark on a terminal
   it draws (see [Tab indicators](#tab-indicators)). Anything that spans tabs belongs to the
   plugin, which is the one party that knows every tab it is attached to.

For either shape:

- Add the package product to the application's dependencies and register the
  plugin in the application's composition root. That line is the only place
  the app may name it; CI fails on any other.
- Store nonsecret preferences with `PluginPreferences(pluginID:)`.
- Expose stable `commandDescriptors` on the plugin for commands that should
  appear in Settings → Key Bindings before connecting. Their IDs must match
  the commands returned by attachments or workspaces. The host namespaces IDs
  by plugin and dispatches against the selected tab's current commands.

The host renders each workspace plugin as a toolbar and palette entry.
A tab plugin kept beside the terminal is a button at the bottom right of
the window, next to Settings; one that opens a picker is an item on the tab's menu. Both
also have a submenu under Terminal.
Inspectors go in the native inspector, settings in Settings → Extensions.
Turning a plugin off closes its tabs and attachments before deactivation.
`TetherPluginKitTests` verifies both shapes independently of tmux;
`app/Plugins/Tmux/Tests` verifies tmux without a server. This interface is a
Swift source API, not a binary ABI or a permission sandbox.

# Key bindings (macOS)

Settings → Appearance → Tab Layout switches between the horizontal titlebar
and a vertical tab list on the left. The layout is saved across launches.
Cmd+S shows or hides the entire tab bar in either layout, without closing any
sessions. View → Show/Hide Tab Bar does the same thing.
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
Plugins report interruptible work through `requiresCloseConfirmation` and describe
the consequences in `closeNote`.

The close-tab confirmation accepts Enter (including keypad Enter) or Cmd+W to
close the tab. Escape cancels. Holding a confirmation key does not count as a
second press; these shortcuts apply only while that confirmation is visible.

Sync stores one record per command in the private `TetherKeyBindings` zone
(`TetherKeyBinding`, with a `value` Bytes field). Both alternatives travel together.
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
as host sync (`./scripts/tether.sh --provision --team <TEAMID>`, then
`./scripts/tether.sh --build-app --team <TEAMID>`). Development builds can create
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
if it still exists, and Files restores its browser directory. Active transfers
are not restarted. Quitting or switching accounts clears this history.
Tab plugins can implement `restorationState` and `restore(from:)` to save
nonsecret metadata and apply it to a new attachment after authentication.
Rename Terminal defaults to Cmd+R and renames the selected terminal
in its tab. Return or keypad Enter saves the name; Escape cancels.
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
Settings, sheets and popovers use AppKit editing, with these additional Unix-style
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

`app/Packages/TetherPluginHost` installs web software beside the built-in
plugins. A package is a manifest plus HTML, CSS, and JavaScript. Install
registers contributions and does not run the page. Activation loads the
page in an isolated WebKit view. The page reaches the app through the
capability API (`document.read`, `storage.plugin`, `host.notify`, `host.ask`,
`host.context`, `host.reconnect`). A compiled plugin calls the same methods on
`PluginContext.services`. The host posts the notification and shows the dialog.
The host rejects native binaries, dynamic libraries, and install scripts. The
canonical note is `.claude/notes/web-plugin-host.md`.

Built-in plugins do not go through this host, and this host does not name
them. Settings → Extensions → Install accepts a package directory on Mac and
iOS and copies it into the app's Application Support at `Tether/Plugins`.
The same section accepts a GitHub repository address and installs that
repository's latest release after the archive passes the same validation.
Installed manifests are discovered at launch. Their panels use the existing
workspace and command palette; enable/disable uses the same toggle as built-in
extensions. Uninstall closes every page and stream before removing the package.
A terminal connection is not required. On Mac,
`Tether.app --install-plugin /absolute/package/directory` is the same
installation path for development.

The GPUI desktop host also provides **Update…** on an installed extension,
including one that is disabled. Pick the replacement package directory. Its
manifest must name the same plugin id. The host validates a complete staged
copy before replacing the installed files, then reloads its pages and terminal
attachments without changing its position, enabled state, stored preferences
or existing network grants. New network URLs require authorization through
**Allow Network Access…**.

For development, the executable exposes the same package updater without
opening a window:

```bash
build/Tether.app/Contents/MacOS/tether-desktop --update-plugin publisher.plugin /absolute/package/directory
```

The command requires an existing installation. Restart a running app after a
command-line update; updates from Settings reload it immediately. An invalid
replacement leaves the installed package intact. A failed publication restores
the old package; an interrupted publication is recovered during the next package
discovery. Package mutation and discovery share a filesystem lock. Updates
also recognize the UUID directory names used by the SwiftUI host. A staging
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
frames inherit it. On a Mac the web view also carries the SwiftUI host's
content rule list, which blocks every `http`, `https`, `ws`, `wss` and `ftp`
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
page; a background page, a hidden panel and a panel nobody pressed get
`permissionDenied`. Copied text loses control characters other than newline
and tab. `host.revealFile` takes an absolute path with no `..` and answers null
whether or not a file is there.

`host.ask` shows the plugin's name under the title. A plugin has one question
up at a time; another asked meanwhile is answered as Cancel.

`tether.context` is set before the page's own scripts run, as on the Mac:
`{hostID, hostLabel, shellLabel, connected}` for the tab the page was opened
against, the same value `host.context` answers. A page opened against no tab,
such as a background page, has no `hostID`. When `tether.reconnect()` resolves,
`tether.context` becomes the context it resolved with; a refused reconnect
leaves it as it was.

A `statusBar` contribution starts one background page while the plugin is enabled.
That page can call `host.status` with `{label, segments: [{color, weight}]}`.
Colours are `0xRRGGBB` integers; weights are finite nonnegative numbers. Tether
paints the ribbon and opens the plugin panel when it is clicked. A saturated
colour breathes, and the tab mark of that same colour breathes on the same
clock. Gray stays still. Background pages have `tether.background === true`;
visible panels have it false.

A panel can call `host.focus` with
`{target?: {host, terminal}, directory?: string, url?: string}`. When `target`
names a tty, the host selects that Tether tab, or the Terminal.app tab on this
machine with the same tty. A directory is used only when no tty was named, and
only to select a Tether tab already in that directory. `url` opens an editor
scheme (`vscode`, `vscode-insiders`, `cursor`, `windsurf`, `zed`, `jetbrains`). A `file` URL is
not opened. The result is `{focused: "tab" | "url" | "none"}`.

A plugin declaring `network` can also declare `networkURLs`: an exact list of
GET endpoints. `network.stream` takes `{url}` and returns `{stream}` after consent.
`tether.onEvent` receives `{stream, type: "data", payload: {event, data}}`, or
`type: "end" | "error"`. `network.closeStream` takes `{stream}`. There is one
stream per activation, bounded to 2 MiB per event; HTTP redirects, cookies,
credentials and direct page network traffic are blocked. HTTPS is supported;
plain HTTP is limited to literal loopback. Disabling the plugin, closing its
panel, or uninstalling cancels its subscriptions. Network parsing runs off the
main actor. Plugins own reconnection policy.

Network access is confirmed once during installation, with the exact endpoint
addresses and a distinction between services on this device and external services.
Approved endpoints are persisted in the managed plugin library and shared by all
background pages and panels. Reconnection, disabling and re-enabling, and app
relaunch never prompt. Runtime requests outside the approved declared scope are
rejected without opening a dialog. Uninstall removes the grant; reinstalling asks
again. Existing installations migrate their declared scope once on upgrade.
Cancellation leaves the plugin uninstalled.

Nerve is a complete example in its repository at `surfaces/tether-web`: a jobs
panel plus a persistent ribbon. Install that directory, then allow its network
permission. It reads `http://127.0.0.1:17890/v1/stream?surface=tether`. Run
`nerve-hub` separately; the web host neither installs nor launches executables.
Reinstalling a changed package requires uninstalling the previous copy first.

## Windows runtime web panels (preview)

Settings → Extensions has an icon-only **Install web plugin** action. Choose
a directory containing `manifest.json` and its web assets. The installer
shows the plugin name and declared network origins, validates the package,
and copies it into `%LOCALAPPDATA%\Tether\Plugins\<id>`. The manifest is
discovered at startup without running the page. Each installed web plugin
also offers **Update…** (same id, replace package) and **Uninstall** (delete
package, unregister, close its workspace tabs). The inspector opens a panel
beside a terminal; **Open … Tab** / Command Palette open the same panel as a
full workspace tab (the Windows shape of macOS `PluginWorkspace`). Disabling
an extension unloads attachments and closes its tabs. No project reference or
product registration line is needed.

This Windows preview supports API 1, runtime `web`, a `panel` and/or `viewer`
contribution, optional `command` contributions, and the permissions
`network`, `service.local`, `document.read` and `storage.plugin`. A `viewer`
contribution lists file suffixes (no leading dot); Files open/preview routes
matching files to that plugin after a one-shot Allow consent, grants the
bytes to the session, and posts `{api:1,type:"document",handle}`. The page
reads them with `document.read`. `storage.plugin.get` / `set` ask once per
activation. `host.notify` shows a dialog titled with the plugin name. The
optional `networkOrigins` field is a list of exact origins, including ports;
HTTP is accepted only for literal loopback IPs, otherwise HTTPS is required.
Optional `glyph`, `summary` and contribution `title` fields supply Windows
chrome and command metadata. Apple's runtime integration is described above.

Each activation uses an isolated InPrivate WebView2 profile and a private
virtual asset origin. The page has no native host objects, direct network,
file navigation, downloads, popups or permission grants. Package validation
rejects path escapes, reparse points, native binary signatures/extensions and
installation scripts. There is no arbitrary process-launch or terminal capability. `service.local` permits `service.ensure` for declared `services` only when the host has registered that service for this plugin. Executable and arguments are host-controlled; health is checked first and a cross-process lock coordinates startup.

The transport is `window.chrome.webview`. On load the host sends
`{api:1,type:"ready",session,context:{hostLabel,theme}}`. Requests use
`{api:1,session,id,method,payload}`; replies use
`{api:1,type:"response",id,result}` or `error`. Session and source checks bind
requests to that view. Supported methods:

| Method | Payload | Result |
| --- | --- | --- |
| `network.get` | `{url}` | `{text}` |
| `network.subscribe` | `{url}` | `{subscription}` |
| `network.unsubscribe` | `{subscription}` | null |
| `document.read` | `{handle}` | `{bytes}` (base64) |
| `storage.plugin.get` | `{key}` | `{value}` or null |
| `storage.plugin.set` | `{key,value}` | null |
| `host.notify` | `{title}` | null |

All network operations are GET-only, with no cookies, credentials, proxies
or redirects, and only declared origins. SSE `data:` frames arrive as
`{api:1,type:"event",subscription,text}`; disconnects return `error`. Requests
and event frames are bounded. Reloading, disabling or closing the attachment
cancels its streams. Theme/host changes arrive as `type:"context"`; command
invocations arrive as `{api:1,type:"command",id}`.

Command-line installation and opening use the same package checks:

```powershell
TetherApp.Windows.exe --install-plugin C:\path\package --open-plugin publisher.plugin
# Already installed:
TetherApp.Windows.exe --open-plugin publisher.plugin
```

The first integrated package is Nerve's `surfaces/tether-web/package` in its
own repository. It reads the existing local hub without a native plugin or
changes to the terminal SDK. Start Nerve or `nerve-hub serve` first; the web
package requests the host-approved installed hub through `service.ensure` when opened or reconnecting. Its preview is display-only and connects as
`tether-web` so other notifying surfaces retain election priority.

Validation:

```powershell
dotnet test tests/plugins/PluginTests.csproj
# Read-only integration against a running local hub:
$env:TETHER_TEST_WEB_PACKAGE = 'C:\path\nerve\surfaces\tether-web\package'
dotnet test tests/plugins/PluginTests.csproj --filter FullyQualifiedName~RealHubTests
```

# Using tmux

Open a local shell or connect to a host. On a Mac, the tmux button at the bottom right, beside Files, opens the session list in the inspector. Choosing a session leaves that list open. On a phone the list is inside the Shell button and closes after a choice.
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

The commands, and the compilers they are pinned to, are in [CLAUDE.md](../CLAUDE.md#working-here);
`python scripts/check.py` runs every check this host can.

Debug builds support `TETHER_HOSTS_FILE=/absolute/path/hosts.json` for isolated UI
fixtures. This does not change the normal host store and is absent from release builds.

## Tab indicators

A native `TetherPlugin` can expose `tabIndicators: [PluginTabIndicator]`. An installed
web plugin declares a `tabIndicator` contribution, which gives it a background page
while enabled, and calls `tether.call('host.tabIndicators', items)` with a complete
replacement array:

```js
[{target: {host: 'studio.local', terminal: '/dev/ttys001'},
  color: 0x0A84FF, label: 'Building'}]
```

`host` is the actual machine's lowercase hostname, not a saved-host label or SSH
alias. `terminal` is the shell's controlling TTY device path. The app reuses its
local producer's TTY or its existing remote TTY discovery, and reads the remote
hostname over the same authenticated lease. If identity cannot be established,
no mark is shown; task titles and working directories are never used for matching.

The host draws one circle in the tab icon's place, in horizontal and vertical
tab bars. The terminal glyph is not drawn beside it. The label is a tooltip
and accessibility description. The circle uses the reported colour and, when
that colour is saturated, the same pulse as the status ribbon. A split
workspace shows the mark for its focused terminal. Disabled plugins contribute nothing. Between
plugins, registration order wins; each plugin must resolve its own domain priority
before reporting. An empty array clears that session's marks. Unloading a session
clears only its own marks; closing a panel does not erase a background page's set.

A mark belongs to a terminal, not to a tab, and is found one way: the registry's
`tabIndicator(onAnyOf:)` over ttys of one machine, the first mark in the reporting
plugin's own order. Everything that draws a mark asks it:

- A tab, for its shell and for `TabAttachment.shownTerminals` — ttys the tab is
  showing besides its own. tmux reports the panes of the session its shell is a
  client of, so a job in a pane marks the tab in front of it.
- A tab plugin, for terminals it draws, through `TabContext.terminalIndicator(ttys)`,
  drawn with TetherUI's `StatusDot` — the same dot and pulse as the tab. tmux puts
  it before a session's name for that session's panes.

Neither plugin names the other, and no surface selects between jobs: that is the
reporting plugin's. Ask while drawing; the host draws again when marks change.

The RPC requires the contribution and accepts at most 512 unique terminal targets,
24-bit integer colors and nonempty labels of at most 256 characters. Invalid updates
are rejected atomically. Connection loss is the plugin's responsibility: clear its
marks rather than leaving an apparently live indicator. No shell input, task
control or arbitrary native code is exposed by this capability. Existing running
shells need no restart: producers can report hostname and TTY with their next event.
