# 0043 — An `ssh` typed in a terminal here gets what is saved for its host

Status: accepted
Date: 2026-12-25
Phase: 6 (extended — routes)

## Context

Cordis logs in to a saved host with its password and one-time code. The same
host reached by `ssh` typed in a local terminal asked for both, although they
are on this device. The system's AutoFill fills only what the Passwords app
holds, one choice at a time, and no app may read that list.

## Decision

**A shell on this Mac is started with `SSH_ASKPASS` naming Cordis's relay
(0028). The app answers with the password or the code saved for the host;
the relay asks in the terminal for everything else.**

- The prompt on the screen is never read: a program on a remote host can
  print any words it likes. Only the local `ssh` runs the relay, and only
  after it has checked the host's key.
- The question proves nothing about who asks, and the socket is open to this
  account. So the app asks the system (`terminal_ssh`): the process at the
  other end is the relay, its parent is the system's `ssh`, and that one's
  arguments are its command line.
- A command line is read only when every option in it is known not to change
  where it leads or whom it trusts (`ssh_command`). With `-F`, or `-o` setting
  a proxy or the host key's checking, the person is asked.
- `ssh -G` says where the command goes. A host is answered for when it is in
  the library under that address, port and user; several there are told apart
  by label.
- Each `ssh` is given an answer once. Asked again, it was refused, and the
  person types. A host set to confirm its logins asks first.
- A key's passphrase, a new host key, and a code from another device are not
  answered.
- Settings ▸ Network ▸ *Fill Saved Logins in Terminals* turns it off
  (`network.json`, `fill`). A person's own `SSH_ASKPASS` is left alone.

## Consequences

- `scp`, `sftp`, `rsync` and `git` over `ssh` get the same.
- So does whatever else runs in the terminal: a script or an agent there can
  log in to a saved host without the person. The setting, and each host's
  confirmation, are the ways to stop it.
- This is no barrier against a hostile program of this same account, which
  could replace what the person runs. It keeps the socket from being a way to
  ask for secrets by name.
- `git` asks for a user name and password through the relay as well; those go
  to the terminal, as they did.
- The socket has one name from launch to launch, so an `ssh` in a `tmux`
  that outlived Cordis reaches the next one.
- `tmux` starts a session with its server's environment, not the shell's, but
  for the names in `update-environment`. The tmux plugin adds these there, so
  a session made or attached to from Cordis has them, and one attached to
  from another terminal has none of them. What already runs in a pane keeps
  the environment it was started with: its `ssh` asks in the terminal.
- What a server asks to be shown as it is typed is hidden: `ssh` does not pass
  that wish to an askpass.
