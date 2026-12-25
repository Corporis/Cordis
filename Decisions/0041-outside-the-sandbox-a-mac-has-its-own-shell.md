# 0041 — Outside the sandbox a Mac has its own shell

Status: accepted
Date: 2026-12-22
Phase: 6 (shipping)
Amends: 0038 ("nowhere else on Apple platforms", "every Mac build is
sandboxed"), 0039 (This Mac through Remote Login, now only in the sandbox)

## Context

0038 sandboxed every Mac build, and 0039 gave This Mac back as an SSH login
to its own `sshd`. A program there is `sshd`'s child, not Cordis's, and is in
an SSH session as far as it can tell. Voice input shows what that costs:
Claude Code's `/voice` records from the microphone of the machine it runs on
and is documented not to work in an SSH session, whoever holds the
permission. Nothing Cordis is granted changes that.

The sandbox is the App Store's condition, not the Mac's. A copy installed
from a disk image has no reason to accept it.

## Decision

**The Mac app ships two ways from one program. The App Store's is sandboxed
and reaches This Mac through Remote Login. The one installed from a disk
image, or by `install-app.sh`, is not, and opens the person's login shell as
its own child.**

- Which one is running is asked at run time (`sandbox::active`): the
  signature decides, not a compile-time feature, so the tests and
  `cargo run` exercise the same code. `platform::local_shell` and
  `platform::this_mac` are never both true.
- The build is not sandboxed unless `--sandbox` says so. `archive.sh` and the
  Xcode project say so, and `archive.sh` still refuses an export without it.
- Outside the sandbox the home folder is not asked for, no folder is kept as
  a bookmark, and OpenSSH's sockets are in `~/.ssh`.
- macOS asks *Cordis* about what a program in its shell wants. So that build
  has the microphone's and Apple Events' usage sentences and entitlements;
  the sandboxed one, which starts no such program, has neither. Cordis itself
  opens no microphone.
- What the sandboxed app kept in its container is copied out at the first
  launch outside it, when this account has no support folder yet: the host
  library, plugins, history, column widths and key bindings. The system does
  the reverse by itself (`container-migration.plist`). A copy, so the App
  Store's Cordis still finds its own; the two do not stay in step except
  through iCloud.

## Consequences

- Voice modes work in a local terminal. On a remote host they do not, as in
  any terminal: that machine has no microphone. Sending it Cordis's would
  take a program on the host and is not decided.
- A terminal at This Mac (0039) and one at `localhost` are different hosts:
  history kept under the first is not reopened under the second.
- A disk image for other people's Macs needs a Developer ID and
  notarization (`package-dmg.sh --notarize`).
