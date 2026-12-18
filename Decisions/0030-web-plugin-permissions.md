# 0030 — What a web package may do beyond reading is declared

Status: accepted
Date: 2026-11-23
Amends: 0023 (the plugin contract), the web plugin host note

## Context

A web package's page reached three things its manifest never named:

- `host.ensureCompanion` made the host run a companion app's native
  executable, and `host.settingsSnapshot` read that app's preferences. The
  manifest accepted one settings address, `nerve://settings`, so the host
  named one third-party plugin and served no other.
- `network.post` and `network.put` wrote to the endpoints a manifest
  declared, though the documentation said those were GET streams.

Installing a package is the person's consent to what it declares
(`networkURLs`). What it did not declare, they were never shown.

The contract carried the web host's plumbing too: `PageCall`, `WebPage`,
`Plugin::{background_page, status_page, network_urls}` and
`Attachment::web_page`, which no built-in plugin implements.

## Decision

- **More permissions, declared like `network`.**
  - `network.write` (needs `network`): the page may POST and PUT a JSON
    object to the endpoints in `networkURLs`.
  - `companion` (needs `settingsURL`): the page may start the service of
    the app that opens `settingsURL` (`host.ensureCompanion`) and read the
    settings that app publishes (`host.settingsSnapshot`). The app must name
    the plugin's id in its `Info.plist` (`CordisCompanionPlugin`), as before.
  - `devices.notify` (added 2026-12-13): the page may send a notification
    to the person's other devices through their own iCloud
    (`host.notifyDevices`), six a minute at most. A notice may name a
    terminal as `host.focus` does; a tap on the iPhone opens it there. Consent lists it as
    `Notifications on your other devices (iCloud)`.
- **`settingsURL` is any custom scheme**, validated: `scheme://host…`, no
  userinfo, no whitespace, at most 2048 bytes, and none of the schemes the
  system, the network or Cordis answer (`http`, `https`, `file`, `smb`,
  `ssh`, `javascript`, `x-apple…`, `cordis`, …). Declared alone, it is
  Settings ▸ Extensions ▸ Open Settings and `host.openSettings`; it starts
  and reads nothing.
- **Consent covers them.** Install, update and reload allow the endpoints
  and the companion's address together; Settings ▸ Extensions ▸ Network
  Access lists each line (`(read)`, `(read and write)`, `(companion app)`)
  and Revoke… withdraws them all.
- **The gateway enforces it.** An undeclared write or companion call is
  `permissionDenied`; a declared one the person revoked is `consentDenied`.
- **The host names no plugin.** `check.py` refuses a custom-scheme literal
  in the web host, the plugin host or `platform/mac.rs`.
- **Web plumbing leaves the contract.** `PageCall`, `WebPage`, a package's
  background and status pages, its attachment page and what it declares
  (`Declared`) are the web host's (`cordis_desktop_core::web_plugins::Package`).
  The registry keeps each installed package as a `Package`, so it knows a
  package from a built-in plugin by type. `Host`'s notification permission,
  companion, panel and network questions stay in the contract: 0023 names
  them as what a plugin may ask.

## Consequences

- A package that used `host.ensureCompanion`, `host.settingsSnapshot`,
  `network.post` or `network.put` must add `companion` or `network.write`
  and be updated or reloaded; until then those calls are refused.
- `host.ensureCompanion` no longer requires a status contribution or a
  granted endpoint; it requires its own declaration and grant.
- A built-in plugin cannot have a page. One that needs it is a contract
  change, made with that plugin (spec §22).
- What 0023 inherited from the SwiftUI host — its plugin switches, strings
  and network grants, and a manifest's `glyph` — is no longer read: that
  app is gone (0027).
