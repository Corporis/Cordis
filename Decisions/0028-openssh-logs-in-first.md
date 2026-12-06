# 0028 — The system's OpenSSH logs in first

Status: proposed
Date: 2026-11-14
Phase: 6 (extended — routes)

## Context

A Mac usually has OpenSSH, and the people Cordis is for often configure
`ControlMaster` in `~/.ssh/config`: one login per host, shared by every `ssh`
after it. Cordis could attach to such a master (`SshClient`, ADR 0019) but
never made one. Its own login was russh's, so whichever came first — Cordis
or a terminal — the other logged in again: another password, another
one-time code, another connection.

## Decision

**On a machine with OpenSSH, OpenSSH logs in, and leaves a master that
Cordis's tabs and a terminal's `ssh` share. The built-in client is the
fallback.**

- Settings ▸ Network ▸ SSH Client chooses *OpenSSH* or *Built-in*
  (`network.json`, `ssh`). Until someone chooses, it is OpenSSH when `ssh`
  is on this machine and can share (`cordis_desktop_core::openssh::Engine`);
  Windows's OpenSSH has no ControlMaster, so there it is the built-in
  client. OpenSSH chosen on a machine that loses `ssh` is the built-in
  client, not a failing login.
- A dial looks for a live master first, whichever client is chosen.
  Otherwise, with OpenSSH, `ssh -M -N -f` logs in
  (`SshClient::start_master`) and each tab is a session on the master it
  left — as files and forwarded ports already were.
- The target is the host's label when `ssh -G` resolves it to this host, so
  the configuration's keys, ProxyJump and ControlPath apply exactly as for
  `ssh <label>` in a terminal, which then shares the master. A host the
  configuration does not name is spelled out (`-p`, `-l`, `-i`, `-J`). A
  configuration with no ControlPath gets `~/.ssh/cordis-%C`, so Cordis's
  own sessions still share; one that keeps no master after its last session
  gets `ControlPersist=600s`.
- Hosts whose way in only Cordis knows stay with the built-in client: a
  Cloudflare tunnel, a key kept in the keychain, a jump host with one.
- `ssh` asks its questions through `SSH_ASKPASS`, which is Cordis's own
  executable acting as a relay (`cordis_desktop_core::askpass`). It hands each
  question to the running app over a Unix socket only this account can
  open, under a token for that login. The app answers as it answers russh:
  the saved password, the code from this device's seed, a passphrase or
  trust dialog — one dialog path.
- Host keys are `ssh`'s: `~/.ssh/known_hosts` and its
  `StrictHostKeyChecking`. A new key is the Trust dialog; a changed one is
  `ssh`'s refusal.

## Consequences

- A one-time code is no reason to skip a master: the master already
  answered it (`Host::allows_master`). A confirmation or an approval from
  another device still is.
- Cordis's own host-key pins do not apply to an OpenSSH login; `ssh`'s
  `known_hosts` does, as it does for the terminal that shares the master.
- The SDK gained `SshClient::args`, `resolve` and `start_master`, and
  `cordis_local::Command::env` and `status`. It still names no consumer:
  the askpass program is whatever environment the caller passes.
