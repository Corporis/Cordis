# Web plugin host

Runtime plugins are web software. The app loads a manifest and, only when a
plugin is activated, an isolated web page. It does not load a downloaded
executable, dynamic library, or language runtime.

Built-in plugins (Rust crates under `desktop/plugins/`, registered in
`desktop/src/builtins.rs`) are compiled in. Both kinds reach the host through
the same contract, `tether-plugin` (`Decisions/0023`). This host does not name
the built-in ones.

The host is `desktop/src/web_plugins`. On a Mac the page is a `wry` web view
(`desktop/src/platform/mac_page.rs`) kept off the network by
`desktop/src/platform/mac_page_isolation.rs`. It is not part of the Rust SDK
and not part of `remote-platform-spec.md`.

## What a package is

A directory with `manifest.json` and a web root. Install reads the manifest
and updates the contribution index. The page does not run.

```json
{
  "id": "fixture.host",
  "name": "Fixture",
  "publisher": "Fixture",
  "version": "0.1.0",
  "api": 1,
  "runtime": "web",
  "entrypoint": "web/index.html",
  "ageRating": "4+",
  "link": "https://example.com/plugins/fixture",
  "permissions": ["storage.plugin"],
  "contributions": [
    {"kind": "panel", "id": "panel/fixture"}
  ]
}
```

`runtime` must be `web`. `api` must be `1`. The entrypoint is a relative
HTML file inside the directory.

Allowed files are HTML, CSS, JavaScript, images, fonts, and `.wasm` that
the web view compiles as part of the page. There is no WASI and no native WASM
runtime. The validator rejects Mach-O, ELF, PE, `.dylib`, `.so`, `.dll`,
`.framework`, `.node`, Python native modules, executable bits, symlinks
that leave the directory, and install scripts (`package.json` install
hooks, `requirements.txt`, `setup.py`, `Pipfile`).

Records keep the fields a later catalog needs: identity, publisher,
version, source, permissions, entrypoint, status, age rating, and link.
v0.1 does not ship a catalog, an age gate, or a moderation flow.

## Lifecycle

```text
Installed → Discovered → Registered → Activated → Unloaded
```

Install performs the first three steps and stops at `registered`. No web
view exists yet. `Activated` is the first time a runtime is created.
`Unloaded` drops the view and invalidates document handles. The registry
entry and, while the plugin stays enabled, its contributions remain.

Disable and uninstall remove contributions. An active session is unloaded
first. Uninstall also drops that plugin's stored keys and network grants.

## Capability API

The page talks JSON through `tether.call`: `api`, `session`, `id`, `method`,
`payload`. The web view is one transport. Its handler forwards bytes to the
gateway (`desktop/src/web_plugins/gateway`) and calls nothing else.

The session id in a page message is replaced with the session that owns
the web view before the gateway sees it.

| Method | Permission | Result |
|---|---|---|
| `storage.plugin.get` | `storage.plugin` | A string stored for this plugin id, or null |
| `storage.plugin.set` | `storage.plugin` | Stores a string for this plugin id |
| `host.notify` | none | Posts a notification the host shows. `{title, body}` |
| `host.ask` | none | A dialog the host shows. Returns `{action, value}` |
| `host.context` | none | `{hostID, hostLabel, shellLabel, connected}` for this activation |
| `host.reconnect` | none | Asks the host to reconnect this tab. Returns the context |

`network` requires an exact `networkURLs` list. `network.stream` opens one
GET SSE subscription per activation after consent; `network.closeStream` closes
it. HTTPS is allowed; HTTP only to literal loopback. Redirects, cookies, cached
credentials and direct WebKit network requests are blocked. SSE events are
bounded at 2 MiB and parsed off the UI thread. Events reach `tether.onEvent`;
closing a session cancels its stream. Network consent is collected once during
installation and kept outside the plugin package, in Application Support
`Tether/plugins.json`, keyed by plugin identity and exact approved endpoint. Background pages and panels share the grant across activation,
disable/enable and app relaunch. Runtime requests never ask for consent. Uninstall
removes the grant. On its first launch the host inherits an earlier host's
`.network-grants.json`.

There is no `document.read`: nothing hands a page a document, so a manifest
that declares it is refused at install. A refusal stores nothing. Plugins do
not inherit the app's files, SSH, or keychain.

Consent goes through the one dialog path (`platform::ask`). `host.notify` is a notification the
host posts, and returns without waiting. Network installation prompts name the
plugin, distinguish local and external services, show approved endpoint
addresses, and explain the saved decision. Their verbs are Allow and Install and
Cancel.

## Runtime

A page is activated with a package root and an entrypoint, then unloaded. On a
Mac the page is a `wry` web view over the inspector column (`mac_page.rs`). It
reads the package through `plugin://localhost/` and nothing else; navigation
off that root is refused. Status-bar and tab-indicator contributions own a
background page for their enabled lifetime. The headless `web` feature runs the
script without a window.

The gateway and the RPC types do not mention WebKit, so another platform can
add a web view without changing the plugin model. Windows has none yet.

## Out of scope

File-type routing in the built-in file browser, a
marketplace, shell or filesystem capabilities, and any native, Node, or
Python runtime. A later direct-download build may add a privileged
runtime behind this same API. v0.1 does not.

## Application integration

The host copies validated packages into Application Support `Tether/Plugins`,
then registers each as a plugin in the same registry as the built-in ones,
after them. It rediscovers manifests at launch; enabled state uses the
registry's preferences. No native plugin dependency is added to the app.
Settings owns Install, Update and Uninstall. `--install-plugin <directory>`,
`--update-plugin` and `--uninstall-plugin` use the same operations.

A GitHub repository address installs that repository's latest release. The
address is `github.com/owner/name`, with no branch, tag, or asset name. The
host asks GitHub for the latest release, downloads that release's source
archive, and runs the same validation as a local folder. A repository with
no release is declined. The archive is not executed, and a redirect off
GitHub is not followed.

Native plugins and web pages call one contract. `Host` in `tether-plugin` is
that contract for compiled plugins. The page reaches it through `tether.call`
and the same names on `window.tether` (`notify`, `ask`, `storage`, `reconnect`).
`tether.context` is the tab the page was opened against. The host posts
notifications and shows dialogs; a plugin does not.

Disable/uninstall closes workspaces, cancels in-flight activation and unloads
background pages before dropping files. Activation revalidates both package
contents and the manifest to prevent stale permissions being reused.

The Nerve example lives in Nerve's `surfaces/tether`, independently of the
host, with SSE-driven jobs, structured status and ribbon contributions. Its hub
is an independently running service, not code loaded or launched by the plugin.

## Tab indicator contribution (2026-10-19)

`tabIndicator` grants `host.tabIndicators`: a complete replacement array of
`{target:{host,terminal},color,label}`. The target is a machine and controlling
TTY path, never a tab title (see the 2026-11-03 revision below). The contract
types are `TerminalTarget` and `TabIndicator`; a built-in plugin answers
`Plugin::tab_indicator`.

The gateway validates the complete set before publishing it: at most 512 unique
targets, colors in 0...0xFFFFFF, host/TTY lengths 255/256 and nonempty labels up to
256 characters. Marks belong to activations. Unload clears that session only;
disable/uninstall clears the background too. A tabIndicator-only plugin starts a
background page without creating a ribbon. Competing enabled plugins use registry
order; task priority remains the provider's business.

The app draws one 6pt circle before the tab title, in both tab layouts, for
the focused terminal of a workspace. An unknown/disconnected identity yields no
mark. This slot conveys data only and adds no terminal-input capability.

**Revised 2026-11-03: one name per machine.** A terminal's host is named once,
the same way by the app and by every producer, and compared one way: tab
marks, tab symbols, row landing and tmux's pane claim all use it
(`desktop/src/plugin_host/routing.rs`).

- A remote shell's machine is the `~/.ssh/config` Host it was opened with
  (`connect::ssh_target`). That file is the single source: the stanza decides where
  `ssh` lands, and Nerve's hub reaches the same machine through the same stanza
  and names its jobs by it. The far side's own `hostname` is not used.
- A local shell's machine is this Mac's Bonjour name, `<LocalHostName>.local`
  (`LocalMachine` in `apple/`). The kernel hostname is not used: a Mac takes it from
  the network, so after a reconnect a tab and the agent in it named two
  machines, and the mark vanished.
- No spelling tolerance (`.local` stripping, short names, "the tty is unique
  so any host will do"): with one name there is nothing to tolerate, and a
  tolerant rule in one caller let a click land where the mark would not.
- A folder is matched only against local tabs: a remote tab in a folder of the
  same name is somewhere else.
