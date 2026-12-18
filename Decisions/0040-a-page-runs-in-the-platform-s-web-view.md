# 0040 — A page runs in the platform's web view, and nowhere else

Status: accepted
Date: 2026-12-18
Phase: 6 (shipping)
Amends: 0023 ("The headless `web` feature still runs the script without a window")

## Context

A web package's page ran in two kinds of place. On a Mac and on Windows it
ran in the platform's web view (`wry`: WebKit, WebView2). Everywhere else —
which meant the iPhone, and Linux, where only the gate runs — it ran in Boa,
a JavaScript interpreter linked into `cordis-desktop-core`.

The two were not the same host. The web view's bridge is asynchronous
(`cordis.call` returns a promise) and the page has timers, `matchMedia`,
storage and event streams. Boa's `cordis.call` returned at once, and the
page had none of the rest. A package written for one did not run on the
other: the only package Cordis ships, Nervi, fails on its first line in
Boa. Making Boa a second browser would be writing an engine, which the spec
forbids (§5), and keeping it as it was left two contracts for one package
format — the drift 0023 was written to end. On the iPhone, a page the App
Store reviews is one run by WebKit; a page interpreted by an engine of our
own is downloaded code that is not.

Separately: a background page (a `statusBar` or `tabIndicator`
contribution's) was a hidden, zero-sized child of the workspace window. In
a window, a web view is tied to that window's display. On macOS 27 a Mac
app froze for good with its main thread in
`DisplayLink::addObserver`, waiting on a lock that WebKit's display-link
thread held while it waited on CoreVideo to stop the display link — a
deadlock wholly inside WebKit and CoreVideo, reached by a page that draws
nothing.

## Decision

- **Only the platform's web view runs a page.** WebKit on a Mac and an
  iPhone, WebView2 on Windows. Boa, the headless runner and its tests are
  gone. Where there is no web view a package still installs, and its page
  stays idle.
- **The iPhone hosts pages.** `platform/plugin_page.rs` builds the same
  `wry` view there, a child of the phone's window over the plugin's screen
  (the phone's `Kind::Plugin` region), and background pages as on a Mac.
  The page's isolation — its content security policy, the WebRTC
  constructors removed, and WebKit's content rule list — is the Mac's
  (`platform/apple_page_isolation.rs`). `network.*` is the system curl's,
  on a Mac and Windows; an iPhone has no curl, and answers `unavailable`.
- **The core decides once, for every platform.** The gateway, the
  attachment and the manifest no longer change with the target: what a page
  may call is the same on a Mac, an iPhone and Windows, and the gate's Linux
  job tests all of it. Only the curl transport is a Mac's and Windows'.
- **A background page is in no window.** Once made, its web view is taken
  out of the window (`apple_page_isolation::detach`): tied to no display, it
  does not start and stop a display's refresh callbacks as the window comes
  and goes, and its scripts, calls and replies go on.
- **A hung main thread ends the app.** The stall watch
  (`desktop/src/stall_watch.rs`, `cordis_desktop_core::stall::HangWatch`)
  calls it hung after 30 s without a beat, once the app has been in front
  for 10 s of it — in front as the app last heard, or as the window server
  orders the windows, which does not need the main thread. It writes the
  line to `stalls.log`, takes the stacks where it can, and aborts: the
  system's crash report keeps every thread's stacks, sandbox or not.

## Consequences

- A package is tested where it ships, in WebKit and WebView2. Nothing in the
  repository runs a page's script.
- An iPhone build links WebKit through `wry`, as a Mac build does.
- A deadlock like the one above can still happen in a page someone is
  looking at; it then ends in half a minute with a crash report, instead of
  a window that never answers.
