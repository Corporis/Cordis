# 0027 — The GPUI desktop is the only app

Status: accepted. Amended by 0032 (2026-12-01): the app runs on a phone too.
Date: 2026-11-13
Phase: 4 (hosts)
Supersedes: 0017, 0018, 0020. Amends: 0021, 0022 ("iOS stays SwiftUI")

## Context

Decisions/0022 made GPUI the desktop host and left the others in place
until it reached them: the SwiftUI app on iOS and macOS, its Swift plugin
kit and plugins, the WinUI app, the Swift SDK facade with its
XCFramework, and the C# binding. Together they were about 90k lines of
Swift, C# and XAML.

On a Mac the GPUI desktop has reached them: the workspace, hosts, logins,
the palette, Settings, splits, the built-in plugins and the web plugin
host. On Windows it compiles and its chrome runs; the platform module there
is still a stand-in. Every other app was the same workspace again, in
another UI stack, drifting from this one. Each one also cost the
gate a job: Swift packages, an iOS simulator, an XCFramework, generated
bindings and a .NET build.

## Decision

**One app, one UI stack: the GPUI desktop, on macOS and Windows.**

- **What goes.**
  - The SwiftUI iOS and macOS app, its plugin kit, web plugin host and
    plugins (`app/`).
  - The Swift SDK facade and `CordisFFI.xcframework` (`swift/`).
  - The WinUI app (`app-win/`), the C# binding (`dotnet/`) and the .NET
    tests (`tests/`).
  - The scripts and gate jobs that built or checked them: the iOS build,
    the XCFramework, the consumer check, binding verification, Windows
    publishing and the renderer evaluations.
- **What stays in Swift: `apple/`.** `CordisDesktopServices` is the set of
  Apple services the desktop embeds on a Mac:
  - the host library and its iCloud (CloudKit) sync;
  - keychain secrets;
  - Credential Exchange import;
  - Handoff, and trusted devices that pass one-time codes;
  - key-binding sync, `known_hosts` and `~/.ssh/config` import.

  These need Apple's frameworks, and Swift is how those frameworks are
  reached without writing bindings for each. The package has no package
  dependencies, only system frameworks. It draws nothing and asks
  nothing: the desktop calls it through one JSON C entry point,
  `cordis_desktop_services_v1` (and `cordis_desktop_menu_bar_icon_v1`),
  and every dialog stays on the desktop's one path. `check.py` rejects a
  terminal painter or an alert in it.
- **The credential provider extension stays.**
  `apple/Extensions/CredentialProvider` provides nothing. It exists
  because a password manager offers only an app with one as a Credential
  Exchange destination.
- **`cordis-ffi` stays, as a plain Rust facade.** The desktop uses its
  session, file and render types. UniFFI is gone from it: no
  scaffolding, derives or dependency, and its crate type is a plain
  `lib`. Entry points only a binding called went with it.
- **`cordis-tmux` goes.** The tmux control-mode client was reached only
  through the binding. The desktop's tmux plugin attaches a terminal to
  tmux instead (`desktop/plugins/tmux`). The spec's native integration
  (§17) will be designed fresh rather than restored.
- **The gate follows.** `check.py` jobs are `linux`, `apple` (the pinned
  Xcode, then `swift test --package-path apple`), `desktop`,
  `gpui-release` and `fuzz`. A Windows machine runs `linux` and
  `desktop`.

## Consequences

- A change to the workspace is made once, in Rust, and the gate builds it
  once.
- There is no phone or tablet app. The iCloud record format is unchanged,
  so a later one can join the same library.
- The SDK has no Swift or C# consumer in this repository. (Amended by
  0031: `cordis-ffi` is dissolved into `cordis-core`, and the spec, no longer
  mirrored, describes the crates.)
- Until the Windows platform module lands — the terminal's child HWND,
  dialogs, a secret store, a web view — there is no working Windows app.
  The WinUI app is not kept as a fallback in the meantime.

## Not yet

- The Windows platform module (`desktop/src/platform/`, 0022).
- A non-Rust consumer of the SDK. It would choose its own binding over
  `cordis-core` (0031).
- A tmux control-mode client that draws panes here (spec §17).
- A phone or tablet app, and which UI stack it would use.
