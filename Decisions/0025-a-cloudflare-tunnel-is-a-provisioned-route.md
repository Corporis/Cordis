# 0025 — A Cloudflare Tunnel is a provisioned route

Status: proposed
Date: 2026-11-12
Phase: 6 (extended — forwarding)

## Context

Decisions/0024 gave a host a second way in: a WebSocket that an edge carries
to its SSH port. Something has to be at the far end of it. A development
machine behind a bastion, with no public address and no inbound port, can
keep an outbound tunnel open to Cloudflare. The bastion may then go down
while the tunnel stays up.

A person should not have to install and configure that tunnel by hand on
every machine. They are already logged in to the machine from Tether; that
login can do it.

## Decision

**The desktop host makes the tunnel through Cloudflare's API, and puts the
connector on the machine through the terminal already logged in to it.**

- **The API token belongs to the person.** It is a Cloudflare API token
  with Tunnel: Edit and DNS: Edit, checked against Cloudflare before it is
  kept. It is kept in this device's keychain (Settings ▸ Network) and never
  leaves the device. The machine is given only the connector token for its
  own tunnel.
- **The tunnel is remotely managed** (`config_src: cloudflare`):
  - Its ingress sends the hostname to `ssh://localhost:22` and everything
    else to `http_status:404`.
  - A proxied CNAME points the hostname at `<id>.cfargotunnel.com`.
  - A record already at that hostname is taken over only when it is
    another tunnel's. A record of any other kind is someone else's, and
    the setup stops.
  - Tunnels are named `tether-<label>-<suffix>`.
- **The tunnel is kept on the host record as soon as Cloudflare has made
  it** (`tunnel: {hostname, tunnelID, accountID}`; 0024). A setup cut short
  is finished by running it again: the second run asks Cloudflare for the
  same tunnel's token instead of making another.
- **The machine needs no root** (`install-tunnel.sh`, POSIX `sh`):
  - The connector is downloaded from cloudflared's latest GitHub release.
    Its SHA-256 is checked against the one the release notes publish, and
    a mismatch is a failure.
  - curl and wget use the machine's own `https_proxy`.
  - On Linux only, for amd64, arm64, arm and 386.
  - It is kept running by a `systemd --user` unit, with lingering when
    the system allows it. When lingering is refused, the person is told
    the tunnel stops with the last login. With no systemd, a `@reboot`
    crontab line and a supervised loop keep it running.
  - Everything goes under `~/.local/share/tether`, `~/.config/tether` and
    `~/.local/state/tether`. `uninstall` takes it all away again.
- **The connector token is never an argument.**
  - The script and `tunnel.env` (`TUNNEL_TOKEN=…`) are copied over SFTP
    into a folder only that account can enter, then made mode 0600.
  - Locally they are staged in a 0700 folder, which is removed once they
    are copied.
  - systemd and the loop read the file themselves.
  - An argument would be in every other account's `ps`.
- **Remote output is data.**
  - The script reports progress as a word in a status file, and Tether
    shows its own sentence for that word, never text the machine wrote.
  - The home directory that comes back is checked before any path is
    built from it.
- **A setup is done when Cloudflare reports the connector healthy, not when
  the script exits.** A connector that runs but never reaches the edge — the
  proxy-only case (0024) — is reported as such.
- **Remove** stops and removes the connector when the host is connected,
  deletes the tunnel and its CNAME from Cloudflare (only the record that
  points at this tunnel), and takes the route off the host record.

## Not yet

- ~~Cloudflare Access.~~ Decided in 0026: every tunnel gets an Access
  application, and the API token also needs Access: Apps and Policies and
  Access: Service Tokens (Edit).
- **The relay for a machine whose only way out is an HTTP proxy.** That
  needs the 0024 spike first.
- **Windows and the Mac (Swift) app.** They read and dial the route already;
  setting one up is the desktop host's alone for now.
