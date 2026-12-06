# 0034 — Handoff beyond the Mac's network

Status: accepted
Date: 2026-12-04
Phase: 4 (hosts)
Amends: 0033 (Handoff is offered, not listed)

## Context

0033's offer carries the Mac's network name and port 2223. A phone on
another network — cellular, another Wi-Fi — hears the activity and
cannot reach that name. Two ways past it are already in reach:

- **A tunnel route.** Settings ▸ Network can put the Mac behind a
  Cloudflare tunnel (`cordis-tunnel`), and a phone dials a tunnel host
  today. The Mac would publish 2223 through it.
- **A tailnet name.** A Mac and a phone on the same Tailscale tailnet
  reach each other by MagicDNS name (`mac.tailnet.ts.net`) from anywhere.
  Cordis needs nothing from Tailscale but the name.

They are not exclusive, and neither is right for everyone: a tunnel needs
a Cloudflare account and a domain; a tailnet needs Tailscale on both.

## Decision

The offer carries an ordered list of ways to the Mac instead of one
address, and the phone tries them in order, as a host with alternate
addresses would (goal 12):

1. the LAN name, as now;
2. the Mac's tailnet name, when Tailscale reports one for this Mac
   (read from the local Tailscale client, never asked of a server);
3. a tunnel route, when the Mac serves Handoff through its tunnel —
   a setting beside Offer Terminals, off by default, since it puts an SSH
   server on the public internet behind Cloudflare Access.

The login key, the pinned host key and "never a host in the library" are
unchanged: whichever way is reached, the server and its key are the same.

## Consequences

- One mechanism — ordered addresses — serves Handoff and ordinary hosts
  (goal 12), so it is built once, in the dial path.
- The tunnel route widens exposure; it stays opt-in and reuses Access.
- Without Tailscale or a tunnel, behaviour is 0033's.
- Both routes were chosen (2026-12-04). The tunnel is a hostname in
  Settings ▸ General ▸ Other Devices that the person's own `cloudflared`
  serves port 2223 at: `cordis-tunnel` dials, it does not publish.
- The tunnel is the general fallback of a direct host that names one
  (`Host::tunnel_fallback`), dialled as that host, so the key pinned at its
  first address is the one checked.
