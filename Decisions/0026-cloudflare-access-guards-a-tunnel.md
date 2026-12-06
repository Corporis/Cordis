# 0026 — Cloudflare Access guards a tunnel

Status: proposed
Date: 2026-11-13
Phase: 6 (extended — forwarding)

## Context

Decisions/0025 put a host's SSH port behind a Cloudflare Tunnel hostname.
Without anything in front of it, that hostname reaches the port from
anywhere: the machine's own login is all that stands in the way. Cloudflare
Access can stand in front of a hostname and let through only a service
token it knows, or a person who has signed in.

Two kinds of device reach a tunnel. One holds the person's API token (0025)
and can make itself a service token. The other — another computer, later the
phone — holds nothing, and has to sign in through a browser, as
`cloudflared access` does.

How an edge is signed into is a consumer's business (0024): this is the
desktop host's, under `desktop/core/src/cloudflare/`, and the SDK still knows only
a WebSocket route with headers.

## Decision

**Every tunnel Cordis makes gets an Access application, and two account-wide
policies decide who it lets through.**

- **One application per hostname** (`self_hosted`, named `Cordis — <host>`,
  24-hour sessions, kept out of the App Launcher, `401` rather than a
  redirect when a service token is refused).
  - It is made before the hostname's DNS record, so the name never
    resolves unguarded when Access can be had.
  - Its id is kept on the host record (`tunnel.accessAppID`; 0024's field).
  - An application someone else put on the hostname is theirs: the setup
    stops rather than take it over.
- **Two reusable policies** link to every such application:
  - *Cordis devices* (`non_identity`): the service tokens of devices that
    hold an API token.
  - *Cordis people* (`allow`): the emails that may sign in through a
    browser, set in Settings ▸ Network. Made when the first email is saved,
    and linked then to the applications already made.
- **A device with the API token has a service token** (`cordis-<device>-…`,
  one year), one per account.
  - It is made at the first setup in an account and kept in the keychain.
    Cloudflare gives its secret once.
  - It is added to *Cordis devices*.
  - It is sent (`CF-Access-Client-Id`, `CF-Access-Client-Secret`) only to a
    tunnel whose record names that account.
- **A device without one signs in through the browser**, as cloudflared does
  (`token/transfer.go`):
  1. The edge is asked which application guards the hostname
     (`cf-access-metadata`). Its answer is believed only for:
     - the hostname asked;
     - a sign-in domain under `cloudflareaccess.com`;
     - an issue time within the last day.

     cloudflared also verifies its signature. Here the TLS to the hostname,
     which the system verified, is relied on instead.
  2. A key pair is made for this one sign-in. The browser goes to the
     hostname's `/cdn-cgi/access/cli` with its public half.
  3. Cloudflare's transfer service is polled until it holds the token,
     sealed to that key in a NaCl box. The box is opened with the
     primitives russh already builds — `curve25519-dalek`, `salsa20`,
     `poly1305` — rather than a NaCl crate. `crypto_box` was weighed and
     refused: its repository is small, and its last release is from 2023.
     A Go-sealed vector is the test, and a changed bit fails it.
  4. The token is kept in the keychain for that hostname, and sent as
     `cf-access-token` while it has more than a minute left.
- **A sign-in comes before a service token** when both are kept. One made
  after Access refused the service token — revoked from another device — is
  the newer word.
- **Sign In is asked, not assumed.**
  - When a login's only way left is a tunnel whose Access wants a sign-in
    (`SignInRequired`, 0024), the window asks "Sign In to Reach <host>", with
    Not Now and Sign In.
  - Agreeing opens the browser and dials again once the token is kept.
  - Not Now ends quietly.
- **Settings ▸ Network shows what the account holds**, read from Cloudflare:
  - *Machines*: the `cordis-` tunnels, with their hostname and whether the
    connector is up.
    - One no host has can be added as a host. The editor opens with its name
      and tunnel; its identifiers are kept once it is saved.
    - Any can be removed. A host's goes through that host's Remove Tunnel.
  - *Devices*: the `cordis-` service tokens, this device's marked.
    - Revoke takes a token out of *Cordis devices* and deletes it.
    - When it is the last one, the policy keeps a rule that can no longer
      match rather than become empty.
- **Access that cannot be set up does not undo the tunnel.** The setup
  finishes and says why. The host page then:
  - says anyone can reach the SSH port;
  - offers Protect with Access, which runs that step alone.

  The machine's login still applies, as in 0025.

## Not yet

- Exchanging the org token a sign-in also returns for other applications'
  tokens without the browser: each hostname is signed into once.
- Refreshing a service token before its year ends.
