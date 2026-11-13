# Tether

Components an application imports to embed a working SSH terminal.

The ecosystem has excellent terminal *applications* and excellent terminal
*engine crates*. It does not have the layer between them: a componentised,
embeddable, customisable SSH terminal with a stable API that an app developer
drops in and wires to their own UI.

That layer is Tether. Its value is composition, boundaries and API — not engine
internals. SSH comes from `russh`, terminal emulation from
`alacritty_terminal`, cryptography from `aws-lc-rs`; what Tether owns is the
lifecycle that binds them, the errors a consumer sees, and an API that stays
stable while the pieces underneath are replaced.

Two products live here: **the SDK**, which is the primary product, and **the
app**, a standalone terminal client and the first consumer of that SDK. The
app is the GPUI desktop. It ships on macOS; on Windows its chrome runs and
its terminal surface is still to come.

## Components

```text
crates/tether-terminal  bytes → screen state + damage; input encoding
crates/tether-ssh       transport, authentication, host trust, channels, shell
crates/tether-local     a shell on this machine, the other producer
crates/tether-core      session orchestration + the public API
crates/tether-files     SFTP over any byte stream
crates/tether-tmux      tmux workspaces over any transport
crates/tether-render    terminal state → GPU draw
crates/tether-ui        shared window chrome; the terminal and platform services stay out
crates/tether-ffi       the session, file and render types the desktop uses
desktop/                the app: the Windows and Mac host in GPUI (Decisions/0022)
apple/                  the Apple services the desktop embeds on a Mac
```

A Rust application depends on the crates. A Swift facade for outside
consumers will be designed again (Decisions/0027).

`tether-terminal` links no SSH symbol. That is not a convention — it is how the
byte-stream boundary is proved by the build graph rather than asserted in a
document.

## Building

For repository development, install the commit gate once per clone with
`python3 scripts/install-hooks.py`. See [commit checks](docs/commit-checks.md)
for platform coverage and required tools.

The Rust toolchain is pinned in `rust-toolchain.toml` and Xcode in `.xcode-version`;
`rustup` and the Apple gate hold a build to both.

```bash
cargo build
cargo test
cargo tree -p tether-terminal   # must show no russh
cargo run -p tether-desktop --features gui   # the GPUI app
./scripts/tether.sh --build-app # macOS GPUI app at build/Tether.app
swift test --package-path apple # the Apple services
```

To replace a signed macOS installation, build with its Apple development team
using `--team`. The app keeps the same bundle identity, icon and Apple service
profiles.

## Where to start

`.claude/notes/remote-platform-spec.md` is the defining specification, mirrored
byte-for-byte in `molab-apple`, a consumer.

The workspace uses GPUI with built-in Files, Ports and tmux plugins and
installable web extensions. See [frontend extensions and tmux](docs/plugins.md).

### Quick Terminal (macOS)

Press **Control + `** to show the workspace window at the top of the display
under the pointer, whichever screen that window was on. Press it again and the
window goes back to its previous size, position, and visibility. The two
sizes are remembered apart, and the terminal is laid out again for whichever
one is showing, so it fills that window. The Dock and
the menu-bar icon open the window there; only the shortcut summons it onto the
pointer's display. Hiding keeps terminals and splits running. The shortcut
works while another app is active and can be changed under **Settings → Key
Bindings → Toggle Quick Terminal** (two bindings are supported). Right-click
the menu-bar icon for Show Main Window and Quit Tether. **Settings → General
→ When the Window Closes** chooses what the close button does. Quit ends
Tether, and still asks when a terminal is live. Hide keeps the sessions,
removes the Dock icon, and leaves the menu-bar icon.

**Settings → General → Quick Terminal** controls the menu-bar button and global
hotkey, plus automatic hiding when switching apps. Turn off **Hide When
Switching Apps** to keep the summoned window up until the shortcut closes it.
**Keep Window on Top** applies while the window is in its ordinary place.
Shortcut registration conflicts appear in General settings; choose another
combination there rather than changing another app.

MIT licensed.
