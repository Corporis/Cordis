# 0029 — The host library has one writer

Status: accepted
Date: 2026-11-23
Phase: 4 (hosts)
Amends: 0027 (what stays in Swift)

## Context

0027 left the host library in `apple/`: `HostStore` opened
`identity.sqlite`, and so did the desktop's `Library`. Both wrote it. Swift
wrote on an iCloud fetch, on an iCloud receipt, on a credential import, on an
account switch, on device trust, and twice at every launch to undo what the
SwiftUI app had done. The desktop wrote everything a person changes.

Two writers drifted in the ways two copies do:

- Swift decoded the library strictly and read it before every write. A value
  the desktop wrote that Swift could not decode (an authorization's state
  as free text) stopped iCloud sync, and nothing said so.
- Swift dropped every field it did not model, the desktop kept them, and each
  wrote back what it had read.
- Pruning, letting go of keychain items, the secrets a library points at and
  the security digest were written twice, once per language.
- Each told the other through a side channel whose answer nobody read: the
  desktop's `libraryChanged`, and a revision Swift bumped for a 750 ms poll.
- The keychain's password service was a constant on one side and the bundle
  identifier on the other.

0027 also listed `known_hosts` and `~/.ssh/config` import as Swift's. They
were not: the desktop reads both (`desktop/core/src/known_hosts.rs`,
`desktop/core/src/config_import`). The Swift that did — including one path that
could write `~/.ssh/config` — was no longer reached from the entry point.

## Decision

**The desktop is the library's one writer.** `desktop/core/src/library` is the
only code that opens `identity.sqlite`, and the only code that writes a host's
key, password, seed or this device's identity to the keychain.

- **Swift brings changes; the desktop applies them.** CloudKit's fetched
  records, its receipts, a library it removed or reset, the sync engine's
  state, an account signed in or out, device trust and a password manager's
  chosen items are queued in Swift as changes (`LibraryMirror`). Each poll
  takes them (`takeLibraryChanges`) and applies each with `Library::apply`.
  A record's profile crosses as the text the iCloud record carried; Swift
  never decodes one, so a field this version does not know survives.
- **The desktop hands the library back.** After a change, or when Swift asks
  (`wantsLibrary`), the desktop sends `Library::view` (`library`): each host
  as an approval and an import need it — with the security digest, computed
  only in Rust — device trust and the sync state as Swift gave them, and the
  outbox: the records waiting to go up, with the key, password and seed they
  carry. Swift sends that outbox as it is.
- **Every answer is checked.** A change the library cannot apply, a view
  Swift cannot read, an entry point that does not answer and a keychain item
  that will not go are each a dialog, through the one path, naming what
  failed — said once while the same failure repeats.
- **Device trust is Swift's content, carried whole.** Swift signs and seals;
  it lays a trust change over its copy and queues the whole state, with a new
  identity's key material for the desktop to keep. The desktop drains the
  queue before every hand-back, so the copy never runs ahead of what it
  writes.
- **A deleted host takes its secrets.** What the keychain will not let go of,
  or what another library that cannot be read might use, is written down
  (`keychain-release`), said, and tried again with every later change —
  never kept quietly. Nothing sweeps the keychain: it holds the desktop's
  other items too.
- **Shortcuts are kept in `window.json`.** Swift's `keyBindings.sync.v1` is
  iCloud's outbox for them, not a store: the desktop tells it what changed,
  and takes what iCloud brought (`takeKeyBindingChanges`) into `window.json`
  before applying it. No copy is written for the SwiftUI app.
- **The password service is the desktop's.** Swift reads only device
  credentials, under the service the desktop names in each hand-back.
- **What stays in Swift (superseding 0027's list):** CloudKit sync of the
  library and of shortcuts, Credential Exchange, Handoff and trusted
  devices. `known_hosts` and `~/.ssh/config` are the desktop's, and Swift
  reads the app's own pins only to answer another device's code request.
- **The shims for the SwiftUI app are gone:** its defaults, fonts, plugin
  preferences and key bindings read at launch, `adoptedAliases`, the seed
  that forced confirmation, and trusting every host at every launch.

`check.py`'s `apple` job is the test: no Swift in `apple/` imports SQLite,
names `identity.sqlite`, or adds, updates or deletes a keychain item.

## Consequences

- A change to how the library is shaped is made once, in Rust.
- iCloud is a poll behind: what Swift fetched lands within one poll (750 ms),
  and a record goes up once the desktop has handed it back.
- A fetched change the desktop cannot apply is said, and is not fetched again
  until the sync button reads the whole library — as before, now said.
- The records' format in iCloud is unchanged; another device running an
  older Tether reads what this one sends.
- `identity.sqlite` keeps every field it was given; the `IdentitySnapshot`
  Swift type, `HostStore`, `ConfigAlign`, `SSHConfig`, `SystemKnownHosts`
  and their tests are deleted.
