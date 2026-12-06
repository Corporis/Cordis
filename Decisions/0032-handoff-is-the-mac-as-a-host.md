# 0032 — Handoff is the Mac as a host

Status: accepted. Superseded in part by ADR 0033 (2026-12-03): the Mac is no longer a host in the library; it is offered through Handoff, and paired devices log in with their own keys. The SSH server, the share and the choice of terminal stand.
Date: 2026-12-01
Phase: 4 (hosts)
Amends: 0027 (one app, now on a phone too)

## Context

Handoff exists for one moment: the person leaves the Mac and needs to carry
on with something small from their phone. The first design sent a snapshot
of the workspace to the phone, which then opened sessions of its own to the
same hosts. That is a second workspace, with a second state to keep in step,
and it cannot carry on a terminal that is not reachable from the phone — a
local shell, or a job in front of a prompt.

The phone now runs the same GPUI app and the same `TerminalView` as the Mac.
A session reads from a `Producer`, and SSH is one. `TerminalSession::share`
already gives a second window on a session: the screen as it is, then every
byte after, typing into the same shell, and the last window fitted is the
size the program draws for (tmux's `window-size latest`).

## Decision

The phone is the Mac's second window. The workspace lives on the Mac.

- The Mac serves its open terminals over SSH (`cordis_ssh::Server`; russh
  stays in `cordis-ssh`). Only keys log in. A shell is all a client gets: a
  command, a subsystem or a forwarded port is refused, for now.
- The Mac is an ordinary host in the library — its network name
  (`<LocalHostName>.local`), port 2223, the Mac's user — with no kind field.
  It has a synced key (Create SSH Key), so iCloud gives the phone its
  private half; the server lets in that key's public half.
- The server proves itself with its own Ed25519 key, kept in the app's
  folder, readable by this user alone. The phone meets it as it meets any
  host: strict verification, asked once.
- A device that arrives is shown the terminal in front, unless another
  device has it, then the first no one has (`handoff::choose`). It keeps it
  until it leaves. Leaving ends nothing on the Mac.
- It is off until Settings ▸ General ▸ Other Devices turns it on.

## Consequences

- Nothing new on the phone: it dials the Mac with the SSH client it already
  has. Every key, gesture, menu and plugin is the same code.
- A terminal reached through the Mac is one hop longer. Seeing and running
  commands is unaffected; typing latency is the Mac's network.
- The Mac must be awake and on the same network (Bonjour's `.local`).
  Reaching it from elsewhere is a route (0024, 0025), not something here.
- Plugins that lease a connection (tmux, files, ports) do not yet work
  through the Mac: the server refuses exec, subsystems and forwarding. Doing
  that means forwarding each to the served terminal's own `Connection`.
- The old snapshot Handoff (`workspace/handoff.rs`, `HandoffService`) is
  superseded and goes once this is proven on a device.
