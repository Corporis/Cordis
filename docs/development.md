# Developing Cordis

Components an application imports to embed a working SSH terminal.

The ecosystem has excellent terminal *applications* and excellent terminal
*engine crates*. It does not have the layer between them: a componentised,
embeddable, customisable SSH terminal with a stable API that an app developer
drops in and wires to their own UI.

That layer is Cordis. Its value is composition, boundaries and API — not engine
internals. SSH comes from `russh`, terminal emulation from `libghostty-vt`,
and cryptography from `aws-lc-rs`. Cordis owns the lifecycle that binds
them, the errors a consumer sees, and the stable SDK API.

Two products live here: **the SDK**, which is the primary product, and **the
app**, a standalone terminal client and the first consumer of that SDK. The
app is the GPUI desktop on macOS, Windows and iPhone. The Mac and Windows apps use the shared terminal
renderer and the built-in SSH client. Windows uses ConPTY for local shells
and a DXGI swapchain for the terminal surface.

## Components

```text
crates/cordis-terminal  bytes → screen state + damage; input encoding
crates/cordis-ssh       transport, authentication, host trust, channels, shell
crates/cordis-local     a shell on this machine, the other producer
crates/cordis-core      session orchestration + the public API a consumer imports
crates/cordis-files     SFTP over any byte stream
crates/cordis-render    terminal state → GPU draw
crates/cordis-tunnel    byte streams that are not a plain socket: proxy CONNECT, WebSocket
crates/cordis-view      the view an application embeds: a TerminalView for any GPUI app
crates/cordis-ui        shared window chrome as data; the terminal and platform services stay out
crates/cordis-ui-gpui   that chrome, painted with GPUI
desktop/                the app: the Windows and Mac host in GPUI (Decisions/0022)
apple/                  the Apple services the desktop embeds on a Mac
```

A Rust application imports `cordis-core` — sessions, their leases and
files, the error model and the frontend contract — and `cordis-view` to
draw them: a GPUI application places a `TerminalView` in its own layout
(Decisions/0031).

`cordis-terminal` links no SSH symbol. That is not a convention — it is how the
byte-stream boundary is proved by the build graph rather than asserted in a
document.

## Building

For repository development, install the commit gate once per clone with
`prek install` ([prek](https://prek.j178.dev)). See [commit checks](commit-checks.md)
for platform coverage and required tools.

The Rust toolchain is pinned in `rust-toolchain.toml` and Xcode in `.xcode-version`;
`rustup` and the Apple gate hold a build to both.

The build links Ghostty VT 1.0.1. macOS uses the upstream static library.
Linux and Windows MSVC source builds need Zig 0.17 on `PATH`. The first
build fetches and verifies the pinned Ghostty release files.

```bash
cargo build
cargo test
cargo tree -p cordis-terminal   # must show no russh
cargo run -p cordis-desktop                  # the GPUI app
./scripts/cordis.sh --install   # install and open /Applications/Cordis.app
swift test --package-path apple # the Apple services
```

On macOS, `--install` builds and verifies the app, closes running copies, then
replaces and opens `/Applications/Cordis.app`. Upgrades reuse its signing team.
The installed app is not sandboxed: its terminals are this Mac's own login shell,
and a program in one can ask for the microphone, so a CLI's voice mode works
(`Decisions/0041`). `--sandbox` builds or installs the App Store's app instead,
which reaches this Mac through Remote Login.
It builds release unless `--config debug` says otherwise: an unoptimised GPUI,
shaper and renderer make every frame several times dearer.
For a first team-signed installation, provision the Cordis bundle IDs and iCloud
container with `./scripts/cordis.sh --provision --team <TEAMID>`, then pass
`--team <TEAMID>` to the installer.

`./scripts/cordis.sh --dmg --team <TEAMID>` writes the same app to
`build/dmg/Cordis-<version>.dmg`, for this team's own Macs. For anyone else it
must be notarized: save a profile once with `xcrun notarytool store-credentials`
and add `--notarize <profile>`; Xcode makes the Developer ID certificate.

## Where to start

`Decisions/` records why the components are shaped as they are.
`crates/cordis-view/examples/embed.rs` is the smallest GPUI program that
embeds a terminal: `cargo run -p cordis-view --example embed`.

The workspace uses GPUI with built-in Files, Ports and tmux plugins and
installable web extensions. See [frontend extensions and tmux](plugins.md).

## Pictures

The README's pictures are drawn by the app, off screen, over sample hosts and
sessions: `python3 scripts/readme_media.py` (needs Pillow). It runs
`./scripts/cordis.sh --snapshot <dir>`, which an agent can also use on its own
to see the workspace, Settings, menus and alerts without opening a window.
