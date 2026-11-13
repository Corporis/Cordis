# 0024 — A route is how a host is reached

Status: proposed
Date: 2026-11-12
Phase: 6 (extended — jump hosts, forwarding)

## Context

A development machine on a private network has more than one way in. The
usual way is through a bastion (`ProxyJump`, Decisions/0019). Another is an
edge it keeps an outbound tunnel to, which carries the bytes for its SSH port
as WebSocket messages. A laptop that can only go out through an HTTP proxy
needs that proxy's `CONNECT`. The bastion can be down while the edge is up,
and the opposite can be true too.

`tether_ssh::Connection::connect_over` already takes a handshake over any
byte stream. What was missing was a way to open those streams, and a way to
say "try this way, then that one".

## Decision

**A dial takes routes, most preferred first. A route reaches the first
machine over a transport, then forwards through any jump hosts.**

- **`tether-tunnel`** is a new crate. It opens a `Stream` from a
  `Transport`, which is one of:
  - TCP;
  - TCP through an HTTP proxy's `CONNECT`;
  - a WebSocket over TLS whose binary messages carry the stream, optionally
    itself through `CONNECT`.

  It knows nothing about SSH and nothing about which service runs an edge.
  Upgrade headers belong to the caller. Their values, and any proxy
  password, are never printed.
- **`tether_core::Route`** is `{ transport: Option<Transport>, jumps }`, and
  `Dial::routes` takes a list of them.
  - `Dial::through` is now shorthand for a single route.
  - A dial with no routes behaves as before: one direct route.
  - The session reports which route carried it (`TerminalSession::route`),
    so the consumer can show it.
- **The next route is tried only when the far side could not be reached.**
  That covers a refused or failed socket, a proxy refusal, a TLS failure,
  an upgrade that failed for any reason other than a sign-in, a timeout, or
  a jump host that would not forward. The dial stops, and nothing further
  is tried, on any of these:
  - a host key the verifier refuses;
  - a refused login;
  - a gateway that asks for a sign-in (a redirect, `401` or `403` in answer
    to the upgrade);
  - an address that can never work.

  Going round any of those would hide something the person has to see.
  When every route fails, the error names each route and the reason it
  failed, in the order they were tried.
- **Opening a route's first stream is bounded** (20 s by default,
  `Dial::reach_timeout`). The bound covers only opening the stream: the
  socket, the proxy, TLS and the upgrade. It does not cover the SSH
  handshake, which may be waiting on a person deciding whether to trust a
  host key.
- **Host keys are checked against the machine's own `Endpoint`, never
  against whatever carried the bytes.** A machine is the same machine
  whichever route reached it. A changed key still fails closed, whatever
  route found it.
- **TLS is verified against the operating system's trust store**
  (`rustls-platform-verifier`). A root an organisation installed for an
  inspecting proxy is trusted exactly as the browser trusts it. There is no
  way to skip verification.
- **Plain `ws://` is accepted only to loopback.** Anything a caller puts in
  a header, such as a sign-in token, would otherwise cross a network in the
  clear.
- **Proxy selection belongs to the consumer.**
  `ProxyRules::from_environment` reads `http_proxy` / `https_proxy` /
  `all_proxy` / `no_proxy` with curl's rules when a consumer asks it to.
  The SDK applies no environment by itself, and never to SSH over TCP.
- **The FFI** gains:
  - the `Route` enum (`Direct`, `Jumps`, `WebSocket`);
  - `connect_routes` and `connect_routes_cancellable`;
  - `Session.route()`;
  - two errors, appended last so that existing variants keep their numbers:
    `SignInRequired { host, location }` and `RouteUnusable { cause }`.

  `connect` and `connect_cancellable` are unchanged for callers.

## Dependencies (spec §5)

Downloads are from crates.io on 2026-11-12. All of these are infrastructure
(§5): each provides a primitive, and none shapes our code. Their types stop
at `tether-tunnel`.

| Crate | Governance | Activity | Adoption | Licence |
|---|---|---|---|---|
| `tokio-tungstenite` 0.30 / `tungstenite` | snapview org | 0.30, 2026-07 | 357M / 398M | MIT/Apache-2.0 |
| `rustls` 0.23 | rustls org, several maintainers | 2026-11 | 1.11B | MIT/Apache-2.0/ISC |
| `tokio-rustls` 0.26 | rustls org | 2026-09 | 936M | MIT/Apache-2.0 |
| `rustls-platform-verifier` 0.7 | rustls org | 2026-09 | 223M | MIT/Apache-2.0 |
| `httparse` 1.10 | seanmonstar (hyper's parser) | 2025-03 | 886M | MIT/Apache-2.0 |
| `url` 2 | servo | 2026-01 | 1.06B | MIT/Apache-2.0 |
| `base64` 0.22 | personal, mainstream | 2026-08 | 1.95B | MIT/Apache-2.0 |
| `futures-util` 0.3 | rust-lang | 2026-11 | 1.13B | MIT/Apache-2.0 |

- The TLS provider follows `tether-ssh`: `aws-lc-rs`, or `ring` on Windows.
  That keeps one crypto stack in the graph.
- `tungstenite`'s own TLS features stay off.
- `base64` 0.22 is the version the desktop host already builds.

## What this does not decide

- How an edge is provisioned, signed into or revoked. That is a consumer's
  business, recorded in its own ADR (0025).
- `ProxyCommand` (still undecided, 0019).
- SOCKS proxies and proxies reached over TLS. Both are refused rather than
  misused.
- Reconnecting a session that was lost. That is a later change in
  `tether-core` (spec §16).
