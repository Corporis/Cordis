# Cordis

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
`prek install` ([prek](https://prek.j178.dev)). See [commit checks](docs/commit-checks.md)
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
It builds release unless `--config debug` says otherwise: an unoptimised GPUI,
shaper and renderer make every frame several times dearer.
For a first team-signed installation, provision the Cordis bundle IDs and iCloud
container with `./scripts/cordis.sh --provision --team <TEAMID>`, then pass
`--team <TEAMID>` to the installer.

## Where to start

`.claude/notes/remote-platform-spec.md` is the defining specification.
`crates/cordis-view/examples/embed.rs` is the smallest GPUI program that
embeds a terminal: `cargo run -p cordis-view --example embed`.

The workspace uses GPUI with built-in Files, Ports and tmux plugins and
installable web extensions. See [frontend extensions and tmux](docs/plugins.md).

### Connect to a private SSH server through Cloudflare

1. Create a Cloudflare Tunnel for the server. Run the connector installation command from the Cloudflare dashboard **on the private server**. Wait for the connector to become healthy.
2. Add a published application route for a hostname in your Cloudflare zone, such as `ssh.example.com`. Choose **SSH** and point it at `localhost:22` on the connector machine, or the port where its SSH server listens. [Cloudflare tunnel setup](https://developers.cloudflare.com/cloudflare-one/networks/connectors/cloudflare-tunnel/get-started/create-remote-tunnel/)
3. On the **outside computer**, open **Host → Connect via Tunnel… → Add Tunnel Host…**. Enter the published hostname and SSH username, choose the SSH credentials and save. Select the saved entry under **Connect via Tunnel…**. When Cloudflare Access guards the hostname, complete its sign-in when prompted.

### Quick Terminal (macOS)

Press **Control + `** to show the workspace window at the top of the display
under the pointer, whichever screen that window was on. Press it again and the
window goes back to its previous size, position, and visibility. The two
sizes are remembered apart, and the terminal is laid out again for whichever
one is showing, so it fills that window. The Dock and
the menu-bar icon open the window there; only the shortcut summons it onto the
pointer's display. Hiding keeps terminals and splits running. The shortcut
works while another app is active and can be changed under **Settings → Key
Bindings → Toggle Quick Terminal** (two bindings are supported). A click on
the menu-bar icon brings the main window in front of whatever app is; a
right-click offers Show Main Window, Settings… and Quit Cordis. **Settings → General
→ When the Window Closes** chooses what the close button does. Quit ends
Cordis, and still asks when a terminal is live. Hide keeps the sessions,
removes the Dock icon, and leaves the menu-bar icon.

**Settings → General → Quick Terminal** controls the menu-bar button and global
hotkey, plus automatic hiding when switching apps. Turn off **Hide When
Another App Is Active** to keep the summoned window up until the shortcut closes it.
**Keep Window on Top** applies while the window is in its ordinary place.
Shortcut registration conflicts appear in General settings; choose another
combination there rather than changing another app.

On Windows, **Control + `** shows the same workspace at the top of the
monitor under the pointer. The shortcut also restores the ordinary window
frame and visibility. **Hide Cordis** keeps sessions running and leaves an
icon in the system tray. Right-click it for **Show Main Window** and **Quit
Cordis**. **Ctrl+Shift+C/V** copies and pastes in the terminal.

Windows stores saved credentials in the current user's local app data,
encrypted with Windows DPAPI. The Files inspector browses local drives
directly and uses SFTP for files on SSH hosts.

MIT licensed.
