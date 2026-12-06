# 0017 — The Windows artifact is a DLL, an import lib and checked-in C#

Status: accepted
Superseded by 0027: the WinUI app and the C# binding are gone.
Date: 2026-09-23
Phase: 4 (Windows)

## Context

Decisions/0004 fixed the Apple shape: a prebuilt `CordisFFI` XCFramework, UniFFI's
generated Swift checked in, and a Swift façade as the only published product —
so a consumer builds with Xcode alone, no Rust, no CMake, no network (spec §21).

Windows needs the same claim and the same proof. A WinUI 3 consumer builds
with MSVC and the Windows SDK. Nothing in that toolchain compiles Rust.

## Decision

Three targets, and a consumer sees only the third — the 0004 discipline,
with the platform's own artifact names:

| Target | Shape | Rule |
|---|---|---|
| `cordis_ffi` | `cordis_ffi.dll` + `cordis_ffi.dll.lib` (import) + `cordis_ffi.pdb` | CI-built from pinned sources. Release asset, never a committed binary. |
| `cordis_ffi.cs` | `uniffi-bindgen-cs` output, **checked in** under `dotnet/Cordis/Generated/` | Rewritten by `scripts/build-windows.ps1`; CI fails on a diff. Never hand-edited. |
| `Cordis` | C# class library (`dotnet/Cordis`), the façade | The only target in `products`. Generated symbols stay `internal`. |

A `render` feature on `cordis-ffi` pulls `cordis-render` (wgpu + glyphon) into
the same DLL, so a consumer links one binary for session *and* draw. Apple
builds leave the feature off and keep the XCFramework free of a GPU stack
until 0006's triggers fire.

## Consequences

> Since 2026-11: CI builds and checks the library through `scripts/check.py`
> (`windows` job), and `publish-windows.ps1` runs `build-windows.ps1` for a
> release. `verify-consumer-build.ps1` never compiled its sample and is gone;
> the Swift consumer check (`verify-consumer-build.sh`) remains.

- `scripts/build-windows.ps1` is the source of truth: `cargo build --release
  -p cordis-ffi --features render --target x86_64-pc-windows-msvc`, then
  `uniffi-bindgen-cs --library …` into `dotnet/Cordis/Generated/`.
- `scripts/verify-consumer-build.ps1` mirrors 0004's enforcement: strip
  `cargo`/`rustc`/`cmake` from PATH, build a sample consumer against the
  prebuilt `.lib`/`.dll`, and type-check a file that must **fail** (generated
  symbols unreachable through `Cordis`) with a positive control that must
  succeed. `-parse` accepting anything syntactically valid is why the control
  exists (0004 learned this).
- The first tagged release moves the DLL from a `path:` to a `url:` + hash.
  No URL is written here, because none exists yet.
- `uniffi` is pinned to 0.31 while `uniffi-bindgen-cs` v0.11.0+v0.31.0 is the
  current C# generator. 0.32's metadata is not readable by it. Revisit when a
  0.32 pairing ships (Decisions/0018).

## What this does not decide

Arm64 Windows slices, MSIX packaging, and a NuGet feed. Those arrive when the
x64 consumer gate is green.
