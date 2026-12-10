# 0038 — The App Store is the Apple channel

Status: accepted
Date: 2026-12-09
Phase: 6 (shipping)

## Context

Cordis is to be sold on the Mac and the iPhone through the App Store and
nowhere else on Apple platforms. Two things the app did could not pass
review as they were.

On a Mac, the App Store takes only sandboxed apps, and a child process
inherits its parent's sandbox. Measured on a Mac with a sandboxed probe
spawning `/bin/zsh`:

- `$HOME` is the app's container; the person's `~/.ssh` is refused.
- After the person picks a folder in an open panel and the app starts
  accessing it, children read and write it: `/usr/bin/ssh -G` reads
  `~/.ssh/config`, keys and ControlPath sockets work.
- Even then, nothing outside Apple's system paths executes — Homebrew's
  `tmux`, `~/.cargo/bin`, a copied binary — and `ps` and `sudo` are refused,
  with `com.apple.security.files.user-selected.executable` too.

A local shell that cannot run the person's own tools is a broken terminal.
Termius's App Store build drops its local terminal for the same reason;
Prompt and Secure ShellFish are SSH only there.

On an iPhone the app stayed alive in the background by playing a quiet
tone (`UIBackgroundModes` audio), which guideline 2.5.4 rejects. A Live
Activity runs none of the app's code and keeps nothing alive. iOS 26's
`BGContinuedProcessingTask` does: a task the person starts, with progress
the system shows as a Live Activity with Stop.

## Decision

**The App Store is the only Apple channel, and every Mac build is
sandboxed, ad-hoc builds included, so what passes here passes there.**

- The Mac lists no `localhost` and opens no local shell. Windows keeps
  its own; the phone never had one. A session is SSH on Apple platforms.
- The person's home folder is asked for once, in a dialog and then an
  open panel, when something needs `~/.ssh`; it is kept as an app-scoped
  security-scoped bookmark and opened at each launch. The real home is
  the password database's, never `$HOME`. Declining leaves the built-in
  client, quietly, and Settings asks again. A download folder chosen in
  Settings is kept the same way; `~/Downloads` needs no question.
- OpenSSH still logs in first (0028): `/usr/bin/ssh` is a system binary
  the sandbox runs, and its master socket lives in the granted folder.
- What the sandbox refuses is gone from the Mac: Apple Events to
  Terminal, `tailscale status` (the tunnel name in Other Devices stays).
- The entitlements are the build's, in `scripts/signing.sh`: sandbox,
  network client and server (Handoff's port 2223), user-selected files,
  app-scoped bookmarks, downloads, and an app group, the only name a
  sandboxed app may register the Mach port a second launch hands its
  link to.
- The askpass relay `ssh` starts is its own executable,
  `cordis-askpass`, signed to inherit the sandbox and nothing else: a
  sandboxed child carrying the app's entitlements is killed at launch.
- The question before the panel says what the panel is and what to do in
  it — choose nothing, click Allow — because the panel is the system's and
  its wording is not ours. Choosing another folder is said, and the panel
  offered again.
- On the iPhone, transfers and a timed **Keep in Background** run as
  continued-processing tasks; when one ends, or the system ends it, the
  session reconnects on return and tmux is re-attached.
- `scripts/archive.sh` archives what the build scripts assemble and lets
  Xcode's export sign it for distribution and upload it. What only the
  account holder can do is in `docs/app-store.md`.

## Consequences

- A Mac person loses the local terminal. There is no second Mac build to
  get it back; a person who wants one has Terminal.
- Data written by an earlier, unsandboxed build lives outside the
  container; the sandboxed app does not see it unless migrated.
- A phone session left in the background without Keep in Background drops
  after about thirty seconds, as on every iPhone SSH client, and comes
  back on return.
