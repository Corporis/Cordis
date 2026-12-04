# 0037 — Logging in outside the app

Status: accepted
Date: 2026-12-04
Phase: 4 (hosts)
Touches: 0029 (one writer), 0035 (device keys)

## Context

Three things people expect on an iPhone need SSH from somewhere other
than the terminal in front:

- **Run Command that returns its output** to a Shortcut, as ShellFish
  and WebSSH do. Today Run Command opens a terminal (goal item 22).
- **Upload / Download** from Shortcuts: a file in, a file out.
- **The Files app** (File Provider, goal item 24): a host's files listed
  and opened in Files, as Blink and ShellFish offer.

Today nothing but the app can log in. The secrets — passwords, keys,
one-time-code seeds — sit in the app's own keychain access group
(`<team>.<bundle>`), `ThisDeviceOnly`. The host library is
`identity.sqlite` in the app's container, and the desktop is its one
writer (0029). The Intents and Live Activity extensions read neither.

The three needs are not alike. A Shortcut's intent can run *in the app's
process*: App Intents declared in a framework the app embeds
(`AppIntentsPackage`, iOS 17) are performed there, the app launched in
the background when it is not running. A File Provider extension is
always its own process. It is started by Files when Files wants it,
whether or not the app runs, and it must answer without a window.

## Decision

**1. Shortcuts run in the app, and no secret moves.** Run Command (with
output), Upload and Download are declared in the Apple services
framework (`apple/`) rather than the Intents extension. Each is
performed by asking the desktop through the services' one entry point:
a new request kind, which the desktop runs over the host's lease,
dialling if there is none. The login asks what any login asks, through
`platform::ask`. A host that needs a question while the app is in the
background fails the intent with "Open Tether", rather than asking
unseen. The output comes back as text, with the exit status; a file
comes back as a file. The Intents extension keeps Connect to Host.

**2. The Files app gets a reader, not a second writer.** A File Provider
extension (`apple/Extensions/FileProvider`) lists, reads and writes
remote files over SFTP. To log in it needs:

- *The hosts:* the desktop writes a read-only snapshot of what the
  extension needs (hosts, routes, the IDs of their secrets, pins) into
  an app group (`group.Roy-Kid.Tether`) on every library change. The
  extension never opens `identity.sqlite` and never writes the library.
  0029 stands.
- *The secrets:* host secrets move to a shared keychain access group
  (`<team>.Roy-Kid.Tether.shared`), still `ThisDeviceOnly` and never
  synchronized by the keychain. The app is their only writer and moves
  the existing items once. The extension only reads.
- *Trust:* the extension reads the pins and trusts nothing new. An
  unknown or changed host key, keyboard-interactive beyond a stored
  code, or a password never saved fails with "Open Tether" in Files.
  The one dialog path stays the app's.
- *Device keys (0035):* the Enclave key is made in the shared group
  too, so Files can sign with it. Touch ID is shown by the system.

**3. The extension links the same Rust.** A static library of
`tether-core`, `tether-files` and the library-snapshot reader, behind one
C entry point, the mirror of the Apple services' (`check.py` keeps it
to one). The extension's Swift is the `NSFileProviderReplicatedExtension`
shell around it. Transfers are `tether-files`' own: whole or not at all.

**4. Signing.** New identifiers under the shipping team:
`Roy-Kid.Tether.FileProvider`, the app group, and the shared keychain
group on the app and the extension. `--provision` asks Xcode for their
profiles as it does for the others. A build without them ships no File
Provider, as one without an Intents profile ships no Intents extension.

## Consequences

- Shortcuts gain output and files without any secret leaving the app.
- A second process can read the host secrets. Both processes are signed
  by the same team, and neither device's secrets leave the device. But a
  flaw in the extension now reaches what only the app could reach.
- Files works when the app is not running, for hosts that log in without
  a question. The rest send the person to the app.
- Moving keychain items between access groups is done once, by the app.
  An older build reading the old group finds nothing, which is why the
  move waits for this build to be the one installed.

## Open questions

- Whether a GPUI app launched in the background for an intent starts
  without a scene. If not, intents fall back to opening the app
  (`openAppWhenRun`), which loses the silent Shortcut.
- How much of `desktop/core` the extension needs. The snapshot should be
  small enough that it needs none.
- Whether Files' offline cache is the system's alone, or Tether keeps its
  own, as `~/.cache/tether` holds previews.

## As built

**Shortcuts (part 1).** Run Command, Upload File and Download File are
App Intents types of the Apple services library
(`apple/Sources/TetherDesktopServices/HostIntents.swift`), described by a
`Metadata.appintents` in the app's bundle (`scripts/services-intents.sh`).
The app loads the library first thing at launch, so the system finds the
types when it launches the app for one. Each waits in `IntentQueue` until
the desktop's 750 ms poll takes it (`takeIntents`); the desktop runs it
over a terminal's login, a kept one, or a login of its own, which it keeps
afterwards as a closed terminal's is kept, and answers (`intentResult`).
The request and its answer are `tether_desktop_core::intents`; the work is
`desktop/src/intents.rs`.

- A command runs once without a terminal, for up to 150 seconds; its
  output comes back, and a status other than 0 fails the action with
  what the command said on stderr.
- An upload keeps the file's name and never replaces a file already
  there; a download lands in the action's own temporary folder.
- Nothing asks unless the window is in front. On an iPhone the actions
  bring the app to the front (`openAppWhenRun`), which settles the
  background-launch question for now: a login that needs a question can
  ask it. On a Mac the app runs them where it is; one that would ask while
  the window is not in front fails with "Open Tether to log in to …".
- The extension's terminal-opening action is now **Run in Terminal**; it
  still asks before it runs anything, because a link can come from
  anywhere, where an action is one the person put in their own Shortcut.

**The Files app (part 2).** `apple/Extensions/FileProvider`
is an `NSFileProviderReplicatedExtension`, one domain per host, the
login's home its root; everything it does to a host is
`desktop/file-provider`, a static library behind
`tether_file_provider_v1` (`check.py` keeps it to that and its free).
Two things changed from the decision above, each to one path fewer:

- *The snapshot is a keychain item, not an app group file.* The desktop
  writes it (`tether_desktop_core::shared_hosts`, `desktop/src/shared_hosts.rs`)
  into the app's own keychain group, beside the secrets it names, and
  the extension is signed into that group. So no secret moves, no
  shared group is made, and there is no app group to provision. A key
  file, which a sandboxed extension cannot open, travels in the
  snapshot. Only hosts dialled directly at one address are shared.
- *Device keys stay the app's.* An Enclave key is not offered by the
  extension; a host that only lets it in says to open Tether.

What needs the person fails as `notAuthenticated` with "Open Tether to
log in to …": a host key not already trusted here, a question the saved
password and code do not answer, a refused login. The saved-answer rule
is one function both logins use (`login::saved_for`). A save in an
editor replaces the far side's file; a file made in Finder never does.
A folder is listed whole each time it is asked for; SFTP says nothing
of changes, so the working set is empty and a change made on the host
shows when the folder is listed again.

The same extension is built for the iPhone (`scripts/file-provider.sh`).
There the Files app asks once to turn each host's location on. On the
simulator it was run end to end against a real `sshd` on loopback: the
location listed the login's home, a folder in it, and opened a file in
it, logged in with a key file and a pinned host key.

The extension's identifier, `Roy-Kid.Tether.FileProvider`, is in
`--provision`; a build without its profile carries no extension, and
then the desktop lists no domain. An iPhone signs it with the team's
wildcard profile, a Mac with its own (`--provision`). Installed on a
Mac, each shared host is a location in Finder's sidebar, and opening
one lists the host's files.
