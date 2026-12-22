<p align="center">
  <img src="apple/Assets.xcassets/Logo.imageset/logo.png" alt="" width="128" />
</p>

<h1 align="center">Cordis</h1>

<p align="center">
  <strong>The heartbeat of your remote work.</strong><br />
  A native home for your shells, tmux sessions, files and ports, on macOS, Windows and iPhone.
</p>

<p align="center">
  <a href="#get-cordis">Get Cordis</a> ·
  <a href="#one-connection-everything-on-it">Workspace</a> ·
  <a href="#embed-it-the-agent-sdk">Agent SDK</a> ·
  <a href="./LICENSE">MIT</a>
</p>

<p align="center">
  <img src="docs/media/workspace.png" alt="Cordis on gpu-box: a training run, a job queue and a shell side by side, with tmux sessions in the inspector" width="100%" />
</p>

---

## One connection, everything on it

Sign in to a host once. Your shell, its tmux sessions, its files and its ports
share that one authenticated connection, so the tools you need open beside the
terminal instead of in five other apps. Direct, through a jump host, or through
a Cloudflare tunnel.
Click the menu bar or tray icon to bring the workspace forward. Right-click for the task menu and Settings.

<p align="center">
  <img src="docs/media/workspace.gif" alt="The same workspace in dark and light" width="85%" />
</p>

## tmux, without typing tmux

Pick a session in the inspector and the tab's own shell attaches. Cordis
attaches only at a real prompt, scrollback is tmux's own copy mode, and a
dropped connection comes back to the same session.

<p align="center">
  <img src="docs/media/tmux.png" alt="Cordis attached to the tmux session train: its windows in the inspector and tmux's status line below" width="100%" />
</p>

## Files right where you work

Open the Files plugin to browse the terminal's working directory, preview what
is there, and upload or download over the connection you already have. Paths a
program prints open in your editor.

<p align="center">
  <img src="docs/media/files.png" alt="The Files plugin open beside the terminal, listing its working directory" width="100%" />
</p>

## A real Mac app, and an iPhone one

- **Host library in iCloud.** Save a host once; it is on your Mac and your iPhone.
- **Keys in the Secure Enclave.** They never leave the Mac, and Touch ID signs.
- **Quick Terminal.** Control + \` drops the workspace from the top of the screen, over any app.
- **Hosts in Finder**, **Shortcuts** for run, upload and download, and import from your **password manager**.
- **Pick up on iPhone.** Open a saved host, its terminal and its tmux sessions when you are away from your desk.

| Add a host | On iPhone |
|---|---|
| <img src="docs/media/new-host.png" alt="Settings, New Host: direct, jump host or tunnel, and how to sign in" width="420" /> | <img src="docs/media/iphone.png" alt="Cordis on iPhone: saved hosts and a host's tmux sessions" width="380" /> |

## Looks like yours

Classic, Frosted or Soft, in light or dark, drawn on the GPU while Keychain,
iCloud and Finder stay the Mac's own.

<p align="center">
  <img src="docs/media/themes.gif" alt="Settings in each theme, light and dark" width="75%" />
</p>

## Your agents beside your sessions

[Nervi](https://github.com/Corporis/Nervi), from the same hands, shows what
your agents, builds and jobs are doing. In Cordis it sits next to the
terminals they run in.

## Get Cordis

Cordis 0.1 is built from source. On a Mac:

```bash
git clone https://github.com/Corporis/Cordis && cd Cordis
./scripts/cordis.sh --install      # builds, then installs and opens /Applications/Cordis.app
```

Installed this way, Cordis opens your Mac's own shell, and voice input in a CLI
such as Claude Code works there: macOS asks once for the microphone.

Windows: `cargo run -p cordis-desktop`. Guides for the Cloudflare tunnel and
Quick Terminal are in [Using Cordis](docs/guide.md).

## Embed it: the Agent SDK

Cordis is also the components behind the app: a working SSH terminal an agent
or its host app imports. `cordis-core` gives sessions, files and errors;
`cordis-view` adds a native GPUI terminal you place in your own layout.

```bash
cargo run -p cordis-view --example embed    # the smallest program with a terminal in it
```

Built on [russh](https://github.com/Eugeny/russh),
[libghostty-vt](https://github.com/ghostty-org/ghostty) and
[aws-lc-rs](https://github.com/aws/aws-lc-rs), open source under MIT.
Components, building and the reasons behind them: [Developing Cordis](docs/development.md)
and [`Decisions/`](Decisions/).

## For developers and agents

Every picture on this page is drawn by the app itself, off screen, over sample
hosts and sessions: `./scripts/cordis.sh --snapshot <dir>` writes the
workspace, Settings, menus and alerts as PNGs, so an agent can see the
interface without opening a window, and `python3 scripts/readme_media.py`
redraws this page.

[MIT License](./LICENSE)
