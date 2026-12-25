# 0022 — The desktop host is GPUI

Status: accepted
Amended by 0027: iOS and the interim apps are gone; GPUI is the only app.
Date: 2026-11-09
Amends: 0021 (hosts), the Windows app shape of 0017

## Context

Windows and macOS each carry a whole application: about 11k lines of C# and
XAML, and about 38k lines of Swift. Most of it is the same workspace twice —
tabs, splits, hosts, login questions, the palette, settings, plugins — and
the two drift (`docs/windows-parity.md` exists to track the drift).

`cordis-ui` began as shared chrome painted with GPUI inside a window the
native host kept. GPUI cannot do that. It opens its own window
and has no parent-view option; `Application::run_embedded` needs a platform
whose run loop returns, and the macOS one blocks. Embedding would mean
writing and keeping a GPUI platform of our own, to share one tab strip.

## Decision

**On Windows and macOS, GPUI owns the window, and the workspace is written
once in Rust.** iOS stays SwiftUI.

- `desktop/` is the host: a consumer, like `app/` and `app-win/`. It opens
  the window, owns the workspace model and composes the SDK.
- `crates/cordis-ui` is the shared chrome. It lays out and paints; it opens
  no window and calls no platform API.
- The terminal is a child surface over the terminal rect: a `CAMetalLayer`
  subview on a Mac, a child HWND on Windows. `cordis-render` keeps its own
  wgpu device; GPUI keeps its own. Neither links the other.
- What belongs to a platform — Keychain and Credential Manager, iCloud,
  Handoff, the credential extension, a global hotkey, the menu-bar or tray
  icon, a web view — is a small module under `desktop/src/platform/`. The
  workspace calls free functions there; `platform/mod.rs` picks each one's
  body with `cfg(target_os)` (a Mac module, or a stand-in that answers
  "none"). There is no trait: one platform is compiled at a time, so a
  trait would add a vtable and an object to pass around and decide nothing.
  Mature crates are composed where one does the job (`wry` for the web
  view, `security-framework` for the keychain, `dispatch2` for the main
  queue).
- The quick terminal's hotkey and the menu-bar item are written directly
  against Carbon and AppKit in `platform/mac_quick.rs`, not composed from
  `global-hotkey` and `tray-icon`, because what they do is tied to the
  window they summon:
  - The window GPUI opened becomes a non-activating panel while summoned:
    floating, joining every Space and another app's full-screen one, key
    without activating Cordis. Only a panel can be that, and only the code
    that owns that `NSWindow` can switch its style and put it back.
  - The hotkey is registered with `RegisterEventHotKey` as exclusive. A
    chord another app holds is refused rather than shared, each refused
    chord is recorded, and Settings says so (a dialog when it is set,
    General after). The handler runs inside the window server's event, so
    it only schedules the show or hide for the main queue's next turn.
  - The status item is a template image whose tooltip names the shortcut.
    A click shows the main window; a right or Control click attaches a menu
    (Show or Return to Main Window, Quit) for that one click and takes it
    off again, so the item is a button, not a menu. It is there while the
    quick terminal and its menu-bar preference are on, and while Hide keeps
    it with the Dock icon gone.

The estimate is about 85–90% shared. What forks is the platform module:
roughly 2.5–3.5k lines on a Mac (iCloud, Handoff, Credential Exchange, the
quick-terminal panel) and 1–1.5k on Windows (WSL, DPAPI).

GPUI is Zed's own, at the commit Zed's latest stable release is built with
(`gpui` and `gpui_platform` in the workspace manifest): since v1.33.0 it has
a repository of its own, and Zed's manifest names the commit. Not a crates.io fork: the one
this started on was days old with one publisher, and Zed ships GPUI every
week. Zed's `[patch.crates-io]` does not reach a git dependency; the build
uses crates.io `async-task` where Zed patches its own.

## Consequences

- `app-win/` and the SwiftUI Mac shell stay until the GPUI host reaches
  them, then retire. Two production workspaces is the cost of the interim,
  not the end state.
- Models that are Swift and C# today (`TabSet`, `WorkspaceSplit`, the host
  library, ssh config, `Dialog`, key bindings) move into Rust once.
  The iCloud record format is shared with iOS and does not change.
- Device qualification under 0021 applies to the GPUI host as it did to
  the native ones.

## What this does not decide

Linux packaging, the App Store shape of a Rust binary, or the plugin
contract that replaces `CordisPluginKit` for GPUI views.
