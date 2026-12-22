# 0039 — This Mac, through Remote Login

Status: accepted
Date: 2026-12-13
Phase: 6 (shipping)
Amended by: 0041 (only the sandboxed app; outside it This Mac is a local shell)
Amends: 0038 ("The Mac lists no `localhost` and opens no local shell")

## Context

0038 took the local shell off the Mac: a child of a sandboxed app inherits
the sandbox, so a shell Cordis started could run none of the person's own
tools. A person who wanted one had Terminal.

The Mac has a shell that is not Cordis's child: the one its own `sshd`
starts when Remote Login is on. That shell is the person's login shell,
outside any sandbox, and reaching it is a TCP connection to port 22 on
this Mac, which the sandbox's network client entitlement allows. Every
other part of Cordis — tmux, files, ports, OpenSSH's shared connection —
already works over SSH.

Only System Settings turns Remote Login on; no app may, and the sandbox
could not if one were allowed.

## Decision

**A Mac lists This Mac: an ordinary SSH host at `localhost`, logged in to
as this account, reached through Remote Login.**

- It is listed, never kept: it is not in the host library, so it does not
  sync — on another device `localhost` is another machine — and it is not
  offered to a password manager's import, shared with another device, or
  given another route (`Host::is_this_machine`).
- A dial to it first knocks on port 22 (`remote_login::on`). Nothing there
  is a step to take, not a failure: a question says why — the sandbox, and
  that macOS then starts the person's own shell with all their tools — and
  to allow only their account. **Open Settings** opens Sharing with Remote
  Login's sheet up (`login::REMOTE_LOGIN_SETTINGS`); the login waits for
  the port, up to ten minutes, and dials again by itself. **Not Now** ends
  quietly.
- The question carries a sentence, as the home folder's does (0038): what
  follows is System Settings', and turning on a server is a thing to know
  the reason for before doing.
- The first login takes the account's password. Nothing a Mac's `sshd`
  asks says which password it means, so This Mac's question says it is the
  one the person logs in to the Mac with, as their account
  (`login::this_mac_password`), and the Remote Login question says it will
  be asked. No app can be handed that password, so it cannot be filled in
  the first time.
- Once it has worked, a question offers a key instead (`login::this_mac_key`):
  a P-256 key made here, put in the account's `authorized_keys` over that
  very login, as Remote Authorization puts a key there, with
  `from="127.0.0.1,::1"` and the comment `cordis:this-mac`, replacing the
  line before it (`authorization::this_mac_script`); its private half is
  kept in this device's keychain only (`hosts::THIS_MAC_KEY`). From then on
  This Mac logs in with it and asks nothing. The password is never kept:
  This Mac is not a library host, and a line the person can see in their
  own file is plainer than a copy of their Mac's password. Not Now holds
  for the run. Cordis writes nothing else into `~/.ssh`.
- Windows keeps its local shell (`platform::LOCAL_SHELL`): nothing sandboxes
  it, and Windows has no SSH server by default. A phone has no machine of
  its own to reach.

## Consequences

- Remote Login serves the network, not only this Mac: the question says to
  allow only the person's account, and the firewall and `sshd` settings are
  theirs.
- The shell is a login over SSH: environment from the login shell, not
  from Cordis; `TERM_PROGRAM` only as the server's `AcceptEnv` allows.
