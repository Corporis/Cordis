# One renderer, one host

The GPUI desktop draws every terminal with `cordis-render`: wgpu + cosmic-text
+ glyphon. On a Mac it presents through wgpu's Metal backend. On Windows it
presents through a DX12 swapchain bound to a child HWND that takes no
input (`RenderSurface::from_hwnd`), so keys and the pointer still reach GPUI,
as they do over the Mac's layer. This is one
implementation of terminal drawing, not a renderer per platform sharing a GPU
API.

```text
terminal state → ScreenFrame + palette + damage + pointer overlay
                          ↓ cordis-view RenderSurface
                   cordis-render::draw_update
           cached row layout → shaping → atlas → GPU pass
                          ↓ child surface the host keeps
                  HWND                  CAMetalLayer
               Windows                    macOS
```

Damage carries through: a row the layout did not lay out again, or laid out
to the same runs, keeps the runs it shaped, and every eight rows share one
glyph renderer that is prepared again only when one of its rows changed
(`crates/cordis-render/src/text_rows.rs`). A frame that prepares every
group — every row changed, the atlas filled, or two seconds of partial
frames — is the one that trims the atlas.

## Ownership and interfaces

- The terminal core owns VT state, damage and input encoding, with no UI/GPU
  dependencies. The render crate owns font measurement, layout, shaping,
  glyph caches, colours, selection, links, decorations and cursor pixels.
- The GPUI host owns the window, input/IME, clipboard, accessibility, layout,
  scheduling, visibility and DPI. It keeps the terminal as a child surface over
  the terminal rect (`Decisions/0022`). `cordis-render` keeps its own wgpu
  device and does not link GPUI. The host implements no terminal shader, glyph
  atlas or second grid painter.
- Existing `draw`/`draw_frame` APIs delegate to full updates. `draw_update`
  accepts optional damaged row indices: absent means full, empty means no
  row changes. A new surface still builds all rows. Geometry/font/palette
  changes invalidate caches; pointer/caret updates reuse unchanged text.
- Font size and render dimensions are physical pixels. Host geometry is
  returned to points/DIPs by dividing shared metrics by the same scale.
  Hit testing, terminal resize and IME use those metrics.
- One Ghostty VT render state supplies visible text, cursor and Kitty
  placements. Clean rows keep their shared storage across frames. Frames
  pass image pixels to `cordis-render`, which clips them to the grid and
  draws them in their requested layer. Archives, link detection and
  terminal replies also use that Ghostty terminal.

## Mac lifetime and threading

`RenderSurface::from_metal_layer` synchronously captures a valid CAMetalLayer
on the main thread. Layer creation, geometry changes and destruction stay on
the main thread; draw/resize/font calls are serialized per surface. Before
detaching, the host stops scheduling and calls idempotent `close`. Rust drains
outstanding GPU work when closing.

Hidden and zero-sized surfaces do not submit frames. Resume and scale changes
invalidate geometry and request a full frame. A failed surface is recreated
once; further failure reaches the one dialog path with Retry. There is no
fallback to a second terminal implementation. A compositor skip — surface
timeout or occlusion — is not a presented frame. The host keeps its damage and
draws again; it does not acknowledge that frame.

## Fonts

The shared font catalogue parses system files and imported TTF/OTF/TTC bytes.
Imported faces have SHA256-content + collection-index identities and private
family aliases, so equal names cannot select the wrong file. System and file
faces publish their PostScript id as a family alias beside the public family,
so a stored face id selects that face. A face id that names one face is shaped with
that face for both a normal and a bold run. A family name that names several faces
still selects the bold face for a bold run. Invalid bytes, and a file that parses
no faces, do not change the catalogue. Scanning and measurement are cached;
renderer contexts refresh when the catalogue changes.

What a platform says about its fonts is one interface,
`cordis-render/src/system_fonts`, answered by each platform in its own file:
which fonts there are, the grid's default family, where a missing glyph is
looked for, what wide text defaults to, and the outlines of a face swash cannot
read. A Mac and an iPhone share one answer, CoreText's: the files it lists,
the cascade list it gives the grid's face for the reader's languages (fallback
and the wide face both), and its outlines. iOS ships PingFang with Apple's
`hvgl` outlines only; such a face is kept, shaped like any other, and each of
its glyphs is outlined by CoreText at the weight asked, filled by zeno and
placed as a glyphon custom glyph on the baseline glyphon gives its line
(`outlined.rs`). Windows and the other Unixes read their font folders through
fontdb and keep cosmic-text's fallback.

A face with no file, such as one of CoreText's virtual system faces, can be
registered from its tables; fontations `write-fonts` assembles its OpenType
container. Zero-space-advance faces with incorrect monospaced metadata are
normalized before cosmic-text's monospace fallback scaling.

The app stores imported copies under its own application-support directory and
reloads them on launch. Selection and import are in Settings; the files are not
installed into the OS or synchronized. Font changes update measurements and all
open terminal surfaces. A headless Rust consumer takes `cordis-core` alone and
never links the renderer.

## Validation

Shared pure tests check damage, invalidation, clipping, cursor and pointer marks.
Offscreen GPU tests run the same render pass and read its RGBA pixels, including
first-frame empty damage, text changes, cursor removal, palette and size changes.
Source checks reject glyph atlases, shader pipelines and grid painters in the
Apple services.

Hardware timing remains a short manual observation, not a CI threshold. Retain
CPU/GPU/font/scale/device provenance and compare against the previous release.
Font quality, lifecycle, memory and power require device qualification;
compilation results do not establish those claims. See
[ADR 0021](../Decisions/0021-renderer-unification-is-measurement-gated.md).
