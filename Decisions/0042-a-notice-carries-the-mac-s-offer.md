# 0042 — A notice carries the Mac's offer

Status: accepted
Date: 2026-12-22
Phase: 4 (hosts)
Amends: 0033 (Handoff is offered, not listed)

## Context

A plugin's notice on the phone names the terminal it is about. When that is
a session on the Mac itself, the phone had no way there: the Mac is never a
host in the library (0033), and its offer reaches a phone only through
Handoff, for the terminal in front. The tap opened the app and nothing more.

## Decision

- While the Mac offers its terminals, a notice that names one also saves the
  Mac's offer to the person's private iCloud database: a `CordisOffer` record,
  one per Mac, rewritten with each notice. Its only content is an encrypted
  field, as host passwords and private keys are. The notice names the Mac;
  the push carries no key.
- A tap goes to a terminal already open on the phone, then a saved host of
  that name, then the Mac: the phone fetches the offer and dials without a
  question, since the person tapped their own Mac's notice.
- The phone's shell names the terminal it wants (`CORDIS_TERMINAL`, an SSH
  environment request) and the Mac shows that one, not the one in front, and
  never another in its place. An agent is most often in a tmux session no tab
  shows: the Mac then opens a tab behind the one in front, where the plugin
  that knows the terminal takes it, and the tab stays for the next tap.
- A terminal the Mac cannot reach ends the phone's shell with status 69. The
  phone closes the page and says why: a Reconnect would be answered the same.
- Reconnect reads the offer again, since the key in an older one went with
  the run of Cordis that made it.
- Each terminal reached this way is a host of its own for the run, so what
  plugins run beside it runs where it is.

## Consequences

- 0033 said the login key travels only inside the Handoff activity. It now
  also rests in iCloud, encrypted, readable by this Apple ID's devices. It
  still lives only as long as serving does: the next launch, or the setting
  turned off, makes the stored one useless.
- Reaching the Mac is as in 0034: its network, or the tunnel named in
  Settings. The Mac must be awake.
- A session in another terminal app, outside tmux, is not Cordis's to serve;
  the phone is told it could not be reached.
- The production CloudKit schema needs `CordisOffer` deployed. Until then the
  notice still arrives, and the tap says what is missing.
