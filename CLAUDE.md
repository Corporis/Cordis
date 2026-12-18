# CLAUDE.md

## What this repo is

Cordis is a set of Rust components an application imports to embed a working
SSH terminal. Two products live here: **the SDK**, which is the primary
product, and **the app**, a standalone terminal client and the first consumer
of that SDK. The app is the GPUI desktop, on macOS, Windows and the
iPhone (`Decisions/0027`, amended by `0032`).

The value is composition, boundaries and API — not engine internals. SSH,
cryptography, VT parsing and text shaping are composed from mature upstream
crates (`russh`, `aws-lc-rs`, `libghostty-vt`, `wgpu`, `cosmic-text`).

The defining document is `.claude/notes/remote-platform-spec.md`. Read it
before touching architecture. A consumer embeds the SDK as Rust crates:
`cordis-core` for sessions, and `cordis-view`, which gives any GPUI program
the same `TerminalView` the desktop shows (`Decisions/0031`).

## Where things live

- `Cargo.toml`, `crates/` — the SDK. Crates appear only when they have work;
  an empty crate for a future phase is a layer added "because it may be useful
  later", which the spec forbids (§22).
- `desktop/` — the GPUI workspace (`Decisions/0022`). It owns the
  macOS `Cordis.app` executable and also runs on Windows. `desktop/src` is
  the app, which paints; `desktop/core` (`cordis-desktop-core`) is what it
  decides, which draws nothing — hosts, keys, logins, imports, plugins.
  `desktop/plugin-api` is its plugin contract, `desktop/plugin-draw` the
  inspector a plugin paints, and `desktop/plugins/` the built-in plugins,
  which use them and nothing else (`Decisions/0023`); the file browser's
  logic is `desktop/plugins/files-core`, its view `desktop/plugins/files`.
  `desktop/file-provider` is the Files extension's library, linked into
  `apple/Extensions/FileProvider`.
  `desktop/core/src/web_plugins` is the web plugin host. Everything tmux the
  app shows is in `desktop/plugins/tmux`.
- `apple/` — `CordisDesktopServices`, the Apple services the desktop embeds
  on a Mac: the host library's iCloud (CloudKit) sync, Credential Exchange,
  Handoff, trusted devices and key-binding sync. It writes neither the
  library nor the keychain: what it brings is handed to the desktop, the
  library's one writer, and the desktop hands the library back
  (`Decisions/0029`; `check.py` is the test). A Swift package with no
  package dependencies, reached through one JSON C entry point
  (`cordis_desktop_services_v1`). It draws nothing and asks nothing.
  `apple/Extensions/CredentialProvider` is the extension that makes Cordis a
  Credential Exchange destination; `apple/AppIcon.icon` is the app icon and `apple/Assets.xcassets` the logo.
- `.claude/notes/` — the specification and durable project knowledge.

## Law (never violated)

- **Compose, do not rewrite.** Engines come from mature upstream crates judged
  on the spec's five criteria (§5). A boundary exists to keep a dependency's
  types out of our public surface, never to re-implement it.
- **The SDK does not know its consumers.** No consumer's name, identifier,
  storage path or wording appears in the components.
- **`cordis-terminal` links no SSH symbol.** `cargo tree -p cordis-terminal`
  is the test (spec §3, §8).
- **Producers do not reach each other.** A session reads from a `Producer`;
  SSH and a local PTY are two of them, and neither crate appears in the
  other's tree. `cargo tree -p cordis-local | grep russh` is the test.
- **Backends are confined.** `russh` types stop inside `cordis-ssh`;
  `portable-pty` and `anyhow` stop inside `cordis-local`;
  `libghostty-vt` types stop inside `cordis-terminal`; `russh-sftp`
  types stop inside `cordis-files` (spec §8).
- **Headless first.** The core must connect, authenticate, run a shell and
  expose terminal state with no UI framework linked. An acceptance criterion,
  not an aspiration (spec §15).
- **What paints is GPUI; the rest is core.** No feature switches the
  toolkit off. A crate either paints with GPUI unconditionally —
  `cordis-desktop`, `cordis-ui-gpui`, `cordis-plugin-draw`,
  `cordis-plugin-files`, `cordis-view` — or links no toolkit at all: the
  SDK's core, `cordis-ui`, `cordis-desktop-core`, the plugin contract,
  tmux, ports and `cordis-plugin-files-core`. Logic goes in the core,
  where CI and fuzz test it. There is no other toolkit to be compatible
  with: the Mac, Windows and the iPhone are all GPUI.
- **No UI toolkit types in the frontend contract** (spec §14).
- **Chrome, cells, and platform services stay apart.** On Windows and Mac
  GPUI owns the window (ADR 0022). `cordis-ui` lays out the chrome as
  data and `cordis-ui-gpui` paints it; neither opens a window or calls a
  platform API. `cordis-render` draws the terminal into a child surface
  and does not link GPUI. `cordis-view` is the
  terminal any GPUI program embeds (`TerminalView`): it owns its child
  surface and places it at its own bounds, and knows no plugin, chrome or
  desktop. What belongs to a platform — Keychain, iCloud,
  Handoff, the credential extension, hotkeys, tray — lives under
  `desktop/src/platform/`, which reaches the Apple services in `apple/`
  through their one entry point. `cargo tree` and `check.py` are the test.
- **The app names no plugin.** A plugin reaches the app through
  `cordis-plugin`, built-in plugins included: `desktop/src/builtins.rs` is
  the one file that names them, and `desktop/bundled-plugins` the web
  packages the Mac app ships. `check.py` is the test.
- **Errors are ours.** Backend error numbers are diagnostic context, never the
  public API (spec §18).
- **Keyboard-interactive is generic.** Never encode `keyboard-interactive ==
  OTP` (spec §10).
- **Conservative security defaults.** Strict host verification, no trust-all,
  no secret logging; remote data is untrusted input (spec §18).
- **The window is silent chrome.** Icon-only controls, names on hover;
  no sentences in the window; compact, not decorated
  (`.claude/notes/law.md`, app-ui-chrome). Native menus and the command
  palette still use words. Alerts are a title and a verb.
- **Web plugins are web software.** A plugin installed after shipment is a
  manifest plus HTML, CSS, and JavaScript in an isolated web view. The host
  does not load downloaded native code. Host access goes through the
  capability API (`.claude/notes/law.md`, web-plugin-host).
- **One dialog path.** Every alert, confirmation and question — the app's,
  a plugin's, a handshake's — is a `cordis_desktop_core::dialog::Dialog` shown
  through `platform::ask`. On a Mac and Windows the app draws it
  (`desktop/src/dialog.rs`), and ⌘C copies what it says; on an iPhone only
  `desktop/src/platform/ios_dialog.rs` touches `UIAlertController`; the
  Apple services ask nothing. `check.py` is the test.
  A failure a person has to act on is one of these, naming the host and the
  reason — not a page left in a tab. Their own *no* ends quietly.
- **Every window exists once.** A thing is managed on one page, and every
  way to it opens that page rather than a sheet or window of its own. Hosts
  are Settings ▸ Identities: the host picker's list and add buttons, Edit…,
  Identity…, Manage Hosts and a password manager's import all open Settings
  there, with the host (edited in place, saved as it changes) or the import
  pushed over the list
  (`desktop/core/src/settings.rs`).

## Working here

Install the repository-local commit gate once per clone with
`prek install` (`.pre-commit-config.yaml`). It rejects untracked files. On a Mac a
commit runs `linux` only: source checks, `cargo fmt`, Clippy, and `cargo test`
over the core — every crate but the five that paint (`GPUI_CRATES`), so no UI toolkit is
compiled. The `desktop` job builds and tests those five.
Before a push, run the Mac jobs here:
`python scripts/check.py --job apple --job desktop --job gpui-release`.
GitHub Actions runs one job, `linux`, on a push to master; nothing on dev,
nothing nightly, no other platform. A Windows machine runs `linux` and
`desktop`; fuzz runs with nightly Rust, by hand. See `docs/commit-checks.md`.
Commits go straight to dev and master. A CI job is one `check.py --job <name>`.

```bash
./scripts/cordis.sh --help                        # every flag, in one place
./scripts/cordis.sh --check                       # cargo clippy --workspace --all-targets -- -D warnings
./scripts/cordis.sh --test                        # cargo test --workspace
./scripts/cordis.sh --build-app                   # macOS Cordis.app
./scripts/cordis.sh --install                     # release, replacing /Applications/Cordis.app: a running one is killed, the new one opened
./scripts/cordis.sh --build-ios                   # build/Cordis-iOS.app for the simulator; --device --team <TEAMID> for an iPhone
./scripts/cordis.sh --snapshot build/snapshot     # Settings, chrome, inspector → PNGs + tokens.json, no window

cargo build
cargo test
cargo tree -p cordis-terminal    # must show no russh
cargo tree -p cordis-local       # must show no russh either
cargo tree -p cordis-ui          # must show no gpui, wgpu or cordis-render
cargo tree -p cordis-desktop-core  # must show no gpui: what the app decides draws nothing
cargo tree -p cordis-render      # must show no gpui
cargo tree -p cordis-view        # no cordis-ui, cordis-plugin or cordis-desktop
cargo tree -p cordis-plugin-ports  # the contract only: no gpui, tokio or cordis-core
cargo test -p cordis-ui-gpui --features test-support   # the chrome's click tests
cargo build -p cordis-view --examples  # the embedding proof (spec §27)
cargo run -p cordis-desktop                       # the GPUI host
python scripts/bump-gpui.py                       # GPUI to Zed's latest stable tag

swift test --package-path apple                   # the Apple services
```

To see the UI without a window — an agent checking a change, or a design
file checked against the code — use `--snapshot` (`desktop/src/snapshot.rs`).
It draws sample hosts and a sample session, never this Mac's library unless
`CORDIS_SNAPSHOT_LIBRARY` names a copy, and writes `tokens.json`: the
chrome's colours and metrics as the code has them. A design copies those, not
a screenshot.

The gate runs the cargo and Swift commands above, on this Mac. The app links
nothing from outside this repository; its native plugins are the built-in
ones. Nothing in any suite touches the system keychain.

The compilers are pinned: `rust-toolchain.toml` and `.xcode-version`. Cargo
obeys the first here and on CI, and the Apple gate refuses another Xcode — a
pass on a different compiler is not a pass. Change the file to upgrade.

The gate blocks any `swift test` run that does not print its summary: a
test process has ended mid-run with status 0.

When replacing an installed macOS app, preserve its signing team and application
identifier (`codesign -dv` and `codesign -d --entitlements :-`). Build with the
existing team's `--team`; replacing a team-signed app with an ad-hoc build can
make its saved Data Protection Keychain credentials unavailable. Do not treat
the resulting missing-credential error as a reason to re-enter or delete secrets.

iCloud sync needs a team-signed build; an ad-hoc one runs but never syncs,
and carries no credential provider, so it cannot import from a password
manager either. The app is `Roy-Kid.Cordis` with container
`iCloud.Roy-Kid.Cordis` and extension `Roy-Kid.Cordis.CredentialProvider`
(AutoFill capability on both). The signing team must provision these identifiers.
Profiles come from Xcode's own
store, asked for once per machine and again when they expire:

```bash
./scripts/cordis.sh --provision --team <TEAMID>          # needs xcodegen + Xcode signed in
./scripts/cordis.sh --build-app --team <TEAMID>          # or export CORDIS_TEAM
```

Two things run on demand rather than on every change:

```bash
./scripts/cordis.sh --fuzz 60                     # needs nightly + cargo-fuzz
cargo run --release -p cordis-view --bin frame-cost  # what a frame costs
```

The terminal's compatibility corpus (`crates/cordis-terminal/tests/corpus/`)
is real output recorded from real programs, committed so the test needs none
of them. Re-recording is deliberate:

```bash
./scripts/cordis.sh --record-corpus               # re-record the §12 workloads
CORDIS_BLESS=1 cargo test -p cordis-terminal --test corpus   # then read the diff
```

## Status

Phase 0 is closed. `aws-lc-rs` is the cryptography on Apple targets; Windows
uses russh's `ring` (`crates/cordis-ssh/Cargo.toml`). The
binding seam and artifact shape it decided served the Swift and C# apps,
which are gone (`Decisions/0027`), and so is the facade they were bound
through. `cordis-core` is the one public API a consumer imports — one
`TerminalSession`, its leases and files, `CordisError` and the frontend
contract — and `cordis-view` draws it with `cordis-render`.
`cordis_view::TerminalView` is one session shown and driven
in any GPUI program: keys, the input method, the pointer, selection, the
wheel and links are its own, and it tells its host what happened through
one `TerminalEvent`. The desktop is one consumer, a view per pane; its
example (`crates/cordis-view/examples/embed.rs`) is another.

Phase 2's acceptance is in place — recorded §12 workloads asserted against
screen state, and `cargo-fuzz` over everything that reads remote bytes. Phase 4
draws with the shared Rust wgpu renderer into a child surface the GPUI host
keeps: a `CAMetalLayer` on a Mac, and on Windows a child HWND presented
through DXGI. Neither takes input: keys and the pointer reach
GPUI, and the view handles them. On Windows, GPUI draws the input method's
composing text through a hole in the native surface. There is no second
terminal painter. Pixel readback tests exercise the same shared render pass.

A login asks through dialogs, and reads a question that comes back as the
answer before it refused. A refused saved password is never sent again, and a
password typed at a login is only offered to be kept once it has worked. The
password asked before dialling is a dialog too, not a sheet.

A session reads from a `Producer` rather than from SSH, so
`cordis-local` gives the same `TerminalSession` over a shell on this machine.
On Windows the app lists `localhost` as an ordinary host and opens one at
launch; there is no kind field, and there should not be one. A Mac has no
shell of its own (`platform::LOCAL_SHELL`): the Mac app ships through the
App Store, sandboxed, and a shell there could run none of the person's own
tools. It lists This Mac instead (`Decisions/0039`): an SSH login to the
Mac's own `sshd`, whose shell is outside the sandbox. Remote Login off is
a step, not a failure: a question says why, opens its settings, and the
login dials again once port 22 answers (`desktop/src/remote_login.rs`). The
first login asks for the Mac's own password, said to be that; once it
works, a key let in from loopback only replaces it
(`desktop/src/hosting/this_mac.rs`).

What the sandbox refuses an SSH session, and what stands in
(`Decisions/0038`): a Unix socket outside the container — this app's
masters keep theirs in it (`openssh::own_socket_stem`); a controlling
terminal and `tcsetattr` for a child — `cordis-local` starts it without
one, sets the terminal raw at its first output and signals resizes; and a
signal to a process an earlier launch left — a master it cannot signal is
replaced (`cordis_local::may_signal`).

The sandbox keeps the Mac app out of the person's home folder, whose path
comes from the password database, never `$HOME`, which is the container
(`desktop/core/src/home.rs`). Launch asks for it once — a dialog, then an
open panel at the home folder — and keeps it as a security-scoped bookmark,
resolved at every launch (`desktop/core/src/folder_grants.rs`,
`desktop/src/platform/mac_folders.rs`); a folder a plugin has chosen is kept
the same way. A no ends quietly: `~/.ssh` is not read, the built-in client
logs in, and Settings ▸ Identities ▸ SSH Config can still ask. What the app
keeps for itself stays in the container.

A session also leases a `Connection` — the right to run *another* command where
its shell is running. SSH answers with a second channel and
this machine with a second process, so tmux works on both and is written once.

There is one kind of host, and one source of truth: the host library,
synchronized through iCloud. A host that arrives from another device on the
same Apple ID is trusted — no review. A host's private key, password and
one-time-code seed are equals, and all three travel with that library: what
one device keeps, the others log in with, and letting go of one here lets go
of it everywhere. A host with no key gets one from Create SSH Key, and that
key syncs too. Each secret stays in its device's keychain; the host's record
carries it — all three as CloudKit encrypted fields, which only that Apple ID's devices read — and nothing logs
it. A deleted host takes its secrets out of the keychain; one the keychain
will not let go of is said in a dialog and tried again with the next change.
The desktop is the library's one writer (`Decisions/0029`): on a Mac the
Apple services in `apple/` fetch and send iCloud's records, and hand what
arrives to the desktop, which applies it and hands the library back.

A password manager can export into the library (Credential Exchange). The
export is started there; Cordis is offered as a destination because it
carries a credential provider extension that provides nothing, and the
export arrives at the app as a one-time token. Only the host library
filters it: an item that names an existing host — by its name or address,
for that host's user — is offered for that host, keys, passwords and codes
alike, with what the host already has left unchosen; the rest is folded
away to be given a host by hand or left behind. An import never creates a
host, and nothing the person did not choose is stored. On a Mac
`~/.ssh/config` is read, never written, by the desktop
(`desktop/core/src/config_import`). On launch, when the file would
change a host, a dialog asks whether to import it; agreeing copies the file
over the hosts it names. Declining leaves the library until the next open,
or until Import in Settings, which overwrites those hosts without asking
again. A host the file does not name stays. A quiet read (`ConfigImport`)
still updates a stanza someone edited and never undoes an untouched one.
`~/.ssh/known_hosts` is still only read (`desktop/core/src/known_hosts.rs`).
Shortcuts are kept in `window.json`; iCloud only carries them. The sync
button reads the whole library through iCloud again.

On a Mac GPUI owns the workspace window. The native integration under
`desktop/src/platform/` presents that same workspace as the quick terminal.
The shortcut shows it on the display
under the pointer, as a non-activating overlay — key without making Cordis
the active app, on every Space, another app's full-screen one on another
display included — and only a panel can be that. Closing it puts the window
back at the frame it had, and at the visibility it had. The Dock and the
menu-bar icon open that window where it was; only the shortcut summons it
onto the pointer's display. Settings → General → When the Window Closes
chooses Quit or Hide. Hide orders the window out, leaves the Dock, and keeps
the menu-bar icon; that icon brings the window and the Dock icon back. Quit
still confirms live terminals. Summoning closes no session. Its summoned size
and the ordinary frame are remembered apart: dragged in either place, that
place comes back that size. Returning to either lays the terminal out again,
so the grid fills the window it is in. The grid rests on the bottom edge,
and a status line meets the status bar. Hung from the top and centred while
summoned. Menu actions share the workspace command dispatcher.

tmux is a tab plugin: an accessory on every terminal tab. tmux stays the
program on the far side rather than a pane drawn here: attaching gives the
tab's own shell `tmux attach-session`, and the terminal shows what tmux
draws, its status line and splits included. A tab that is already a client
— whatever runs inside tmux — is switched with `switch-client`; nothing is
typed. A switch made in tmux shows at once: the plugin sets hooks on the
server that signal a channel a command on the lease waits on
(`desktop/plugins/tmux/src/listen.rs`), and reads the server's state every
second only where that cannot be done. A remote shell's tty is looked up
on its connection, as the Mac `ShellTTY` did
(`desktop/core/src/shell_tty.rs`) — first by the `LC_CORDIS_SESSION` mark
each terminal's shell is started with, then by its size — and is that session's alone: a
redial is another shell on another tty, though an OpenSSH lease has the same
id. The attach line is typed only at a prompt that is *seen*
(`Surface::shell_waits`, or the far side's `ps` on its tty). Not knowing —
no tty yet, no answer — types nothing. A shell with a program in front of
it — an agent started outside tmux — opens the chosen session in a new tab
beside it, which attaches at its own prompt. The app never
learns what a session is. Scrolling an attached pane back is tmux's own
copy mode, which the plugin enters and drives; that history is tmux's.
A reconnect dials the address its host's name led to last time, checked
as that name, so behind a round-robin name the tmux is on the machine it
was left on; only when that address does not answer is the name looked up
again (`Connection::address`). A line the plugin runs
without a terminal gets the far side's bare `PATH`, which on a Mac has no
Homebrew: where tmux is not on it, the plugin looks where Homebrew,
MacPorts, Nix and Snap put it, and Settings ▸ Extensions ▸ tmux (or the
panel's Locate) names it by hand (`desktop/plugins/tmux/src/locate.rs`).
A control-mode client
that draws panes here is the spec's later native integration (§17), not
this plugin.

Files are SFTP over the same lease: the `sftp` subsystem
on a remote session, `ssh -s` through a ControlMaster, and this machine's own
`sftp-server` locally — one client, `cordis-files`, over any byte stream.
Transfers land whole or not at all, and nothing is replaced unless asked.
A download, an upload and a removal are each a row while they run — how
far through, in the style's accent, presence and danger, with Stop; a
removal is counted on the far side first. Files pasted into a terminal fill
its tab's foot in the upload's colour as they go.
The browser is a tab plugin kept in the inspector, and a
path printed in the terminal opens with ⌘-click, as every terminal link
does: the terminal finds the shape, the plugin checks it exists. A
relative path is the terminal's: in the pane tmux shows, in the directory
the shell reports, or — a remote shell that reports none — where the
program in front of its tty is working, asked of the far side
(`desktop/core/src/working_directory.rs`; `Surface::working_directory`, which
the browser's first open and its terminal button use too). A name not
there is looked for beside the paths printed around it — `brochure.py`
after `build/build.sh` is `build/brochure.py`. Only when no directory
is known is it guessed at. One not there is said by the link, as a tooltip. Files
copied in Finder, and a picture on the clipboard, paste into a folder of
the cache where the shell runs, sent over the terminal's own files session,
and their paths there are typed, so an agent's command line takes a
screenshot by its path. ⌘V pastes them; ⌃V does too where the shell is
elsewhere, and stays the program's key for text and on this machine
(`desktop/src/workspace/clipboard.rs`).

Space previews; Download keeps a copy that is nobody's business after; on a
Mac, opening a file edits it. The copy opens in whatever the Mac opens it
with and stays watched: a save is written back, and a change on the far side
is brought into the copy, as soon as either happens. A save lands only while
the far side's file is still the one that was opened, and a far-side change
lands only while the copy still matches it. Otherwise the person chooses
Replace, Save as Copy or Discard My Changes; nothing is overwritten unasked.
What lands, lands in the same file, never swapped in under its name: an app
that has it open keeps it, and one that reloads on change does.
Opening a file that already has a copy compares the far side's bytes before
the editor opens it: a file replaced under the same name, size and time
(`cp -p`, `rsync -t`, the same second) is pulled in, or asked about over an
edit, never shown stale. While it stays open, a change is noticed by size
and time only.
An edit copy
lives under Application Support and goes once it is written back and its
editor has quit; one with an edit not yet written back stays across launches.
Previews, and files pasted into a terminal, live in one cache, the same
place on every machine: `~/.cache/cordis` (`previews`, `pasted`), closed to
other accounts, never the shared `/tmp`. Each is a folder named by when it
was made; the app sweeps folders older than a week on a timer, here and on
each machine a terminal is connected to, rather than checking as it writes
(`desktop/src/cache.rs`). Settings ▸ Files shows where the cache is and what
it takes, and clears it.

A session can forward the user's own loopback ports on that machine to this
device. The listener is on this side of the lease — a direct-tcpip channel,
`ssh -W` through a ControlMaster, or the port itself when the shell is
already here — and the inspector lists them.

A program can draw images with Kitty graphics, through tmux's Unicode
placeholders too: the tmux plugin sets a running server's
`allow-passthrough` to `all`, without which tmux drops them and Codex
draws none. `TerminalSession::fit` tells the far side the size of a
cell in pixels, which such programs need. SSH asks for `TERM_PROGRAM` as a
local shell gets it; a server sets it only if its `AcceptEnv` allows. Sixel
and iTerm2's OSC 1337 are not drawn: libghostty-vt does not decode them.

Handoff is offered, as Safari offers a page (`Decisions/0033`). Settings ▸
General ▸ Other Devices serves this Mac's terminals over SSH
(`cordis_ssh::Server`, port 2223, keys only, a shell only) and advertises
the terminal in front as a user activity. The activity carries the one key
the server lets in, made when serving starts: Handoff carries it only to
devices on the same Apple ID, so nothing is paired or approved. A phone that
taps it is asked whether to connect, and is then a second window on that
terminal. The Mac is never a host in the library: the phone lists it for
the run while a terminal is on it (`desktop/core/src/handoff.rs`,
`desktop/src/handoff.rs`).
Away from the Mac's network the offer carries the tunnel named under Other
Devices, which the phone falls back to when the Mac's name does not answer
(`Decisions/0034`); the sandbox cannot ask Tailscale for a tailnet name.

The Mac app ships web packages too, as it ships the built-in plugins:
`scripts/build-app.sh` copies each folder `desktop/bundled-plugins` lists
into the bundle, and launch installs it, or updates it when this app
carries a different copy than it last put in place — an update made since
stays until then (`web_plugins/package/bundled.rs`). One the app ships is
turned off, not uninstalled. An update published from outside the app
(`--update-plugin`, which reaches a folder through the grants launch
resolves) reloads the running plugin within two seconds.

On a phone a plugin whose light sweeps is a Live Activity
(`desktop/core/src/live.rs`, `apple/Extensions/LiveActivity`), and a tap
on it is `cordis://plugin/<id>`, which opens that plugin. A Mac plugin's
notice for other devices arrives as an iCloud push; one that names a
terminal opens it when tapped — on its saved host, tmux's pane claim
selecting the tty (`desktop/src/workspace/noticed.rs`).

A key file's certificate (`<key>-cert.pub`) is offered with it, an
expired one is said before dialling, and a host certificate signed by a
`@cert-authority` in `known_hosts` is trusted for its name without the
question (`Decisions/0036`). A host may also let in *this device's* key: a
P-256 key in its Secure Enclave, Touch ID to sign, never exported. It is
installed and removed as Remote Authorization installs any device's key,
and a host that lets it in is logged in to with it, by the built-in client
(`Decisions/0035`).

Shortcuts run a command and give back its output, upload and download, in
the app's own process: App Intents of the Apple services, taken and answered
by the desktop over a terminal's login, a kept one, or one of its own
(`desktop/src/intents.rs`). In Finder a host is a location: the Files
extension (`apple/Extensions/FileProvider`, its Rust `desktop/file-provider`)
reads a snapshot of the hosts the desktop keeps in the app's keychain group
and asks nothing; what would need a question says to open Cordis
(`Decisions/0037`).

The app draws from one style sheet: `cordis_ui::Style` (the chrome's
roles, the terminal's colours, selection, glass, veil and corners), resolved
into `Tokens` by `desktop/core/src/tokens.rs` and kept in one GPUI global,
`AppTokens`, which every window — workspace, Settings, dialogs, menus, the
palette, plugin panels, Files — reads as it draws and observes, so a theme
chosen in Settings repaints everything at once; metrics are named in
`cordis_ui::Chrome`, a phone's in `Touch`. A person's own look is one file,
`style.json` beside `window.json` (`desktop/core/src/user_style.rs`): a
partial override, per scheme if wanted, made from the chosen theme by
Settings ▸ Appearance ▸ Custom Style, watched and applied on save; what it
gets wrong is said once in a dialog and the rest applies, and a contrast
theme still wins.

A consumer can hand its palette down, and the engine answers the far side's
colour queries from it. Cells still report colour *names* —
§12 is untouched — but "what is your background?" is a question only whoever
draws can answer, and a program that hears nothing assumes a dark terminal and
paints itself over the window. A consumer that says nothing is still silent.
