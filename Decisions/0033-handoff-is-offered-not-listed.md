# 0033 — Handoff is offered, not listed

Status: accepted
Date: 2026-12-03
Phase: 4 (hosts)
Amends: 0032 (Handoff is the Mac as a host)
Amended by: 0042 (a notice carries the offer too)

## Context

0032 made the Mac an ordinary host in the library: its network name, port
2223, a synced key made for it. It worked, and it put the Mac in every
device's host list, as something to edit, delete and dial at any time —
a source of SSH, which it is not. Handoff is a moment: the person leaves
the Mac and carries on with what is in front of them. Safari has the
shape for that. The page in front is offered; the other device shows it
where the system shows Handoff; a tap continues it.

## Decision

The Mac offers the terminal in front; it is never a host in the library.

- While Settings ▸ General ▸ Offer Terminals to My Other Devices is on,
  the Mac serves over SSH as 0032 says, and advertises the terminal in
  front as a user activity (`Roy-Kid.Cordis.terminal`, declared in both
  apps' `NSUserActivityTypes`). Its `userInfo` is strings: the Mac's name,
  its network name, the port, the user, the server's host key
  fingerprint, the terminal's title and a login key (`handoff::Offer`).
  Nothing is advertised while no terminal is in front.
- Who logs in is who is on the same Apple ID. Handoff delivers an
  activity, encrypted end to end, only to devices signed in to the Mac's
  Apple ID and running an app of the same team. So the server lets in one
  key, an Ed25519 key made when serving starts (`handoff::LoginKey`) and
  handed out only inside the activity: holding it is having been given
  the activity. It lives as long as serving does — the next launch, or
  the setting turned off and on, makes another. Nothing is paired or
  approved, and nothing syncs.
- The phone hears the activity when the person taps it and asks, as a
  dialog, "Continue <title> from <Mac>?" — Connect or Cancel. Connect pins
  the offer's host key at the Mac's address (the offer came from the
  person's own Mac through Handoff, so it is not asked again), keeps the
  login key in its keychain, unsynchronised, under the host's id, and dials
  the Mac as a host of this run alone: listed while a terminal is on it,
  never saved, never synced, never restored at the next launch. The key
  leaves the keychain with the host.

## Consequences

- An earlier draft let in the signing keys of devices paired through
  Device Approval. It made the person pair two devices that already share
  an Apple ID, which Handoff itself proves; it was dropped.
- Anyone who reads the activity can log in while the Mac serves. The
  activity is the system's to carry and is never indexed or made public.
  The key is never logged.
- Handoff needs team-signed builds, the same Apple ID, and Handoff allowed
  on both devices. An ad-hoc build advertises nothing anyone hears.
- A Mac that 0032 put in the library stays there until deleted by hand;
  its synced key no longer logs in.
- Only an iPhone continues. A Mac's Apple services catch activities too;
  continuing on another Mac is one more case there, not done.
- The old snapshot Handoff (`workspace/handoff.rs`, `HandoffService`, Take
  Over, Open Received Workspace) is gone, now that this has worked on a
  device. A plugin's state still goes with a closed tab
  (`Attachment::saved_state`), so Restore Tab gives it back.
