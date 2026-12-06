# Commit and CI gates

Install once per clone with `python scripts/install-hooks.py`. The installer
records the interpreter in local Git configuration and enables `.githooks`.
The pinned YAML parser is installed into ignored `.check-deps`, rather than
changing the global Python environment. CI installs the same requirements.
`git commit` then runs `scripts/check.py --staged`; a missing tool or any failed
command blocks the commit. The hook does not fix files, retry failures or stash
your work. Stage all source changes first: partial staging and untracked files
are rejected, so the compiled source matches the index. Ignored build outputs
are allowed. The staged tree hash and index are checked again after validation;
changes staged during a long test run invalidate the result.

Run `python scripts/check.py` manually to validate the working tree. This can
take several minutes because it runs builds and tests.

**One definition of every check.** `check.py` has one function per job —
`linux`, `apple`, `desktop`, `gpui-release`, `fuzz` — and a workflow job is
setup steps and a single `python scripts/check.py --job <name>`, nothing else; `test-check.py` fails
if a workflow runs anything outside the gate, or runs other than `CI_JOBS`.

**The machines here do the work; CI is one job.** A commit on a Mac runs
`linux`: source checks, `cargo fmt`, Clippy, and `cargo test`. Before a
push, run the Mac jobs on the same machine:
`python scripts/check.py --job apple --job desktop --job gpui-release`.
`apple` checks the pinned Xcode and runs `swift test --package-path apple`,
the Apple services the desktop embeds; `desktop` builds and tests the
crates that paint with GPUI — the app, `cordis-ui-gpui` with its click
tests, `cordis-plugin-draw`, `cordis-plugin-files` — and the embeddable
view, which `linux` leaves out so it compiles no toolkit; `gpui-release` fails
once Zed ships a stable release GPUI is not at, and `scripts/bump-gpui.py`
moves the tag. A Windows machine runs `linux` and `desktop`, the workspace
and the GPUI host it also ships. With nightly Rust and cargo-fuzz,
`--job fuzz`. GitHub Actions runs `linux` on a push to master
and nothing else: no dev, no schedule, no other platform.

| Previous failure | Gate that catches recurrence |
| --- | --- |
| Rust formatting and lint errors | `cargo fmt --check`; workspace/all-targets Clippy with warnings denied |
| Linux-only local-shell initializer mismatch | Full workspace/all-targets build and tests on Linux CI |
| Missing Linux CJK fonts | Fontconfig language check before glyph shaping tests; CI installs fonts |
| Hook returns success after a failed check | Negative controls including a real commit in a disposable Git repository |
| Test compiled by Xcode 27.1 here, "unable to type-check in reasonable time" on CI's Xcode 26.6 | `.xcode-version`: the Apple gate refuses any other Xcode |
| Lint on CI's newer `stable` Rust, absent from this machine's | `rust-toolchain.toml` names an exact version; CI runs `rustup toolchain install` from it |
| Two gates in one checkout, and a CI run, sat over an hour with nothing printed | `check.py` takes a lock, so a second gate refuses; a command silent for ten minutes is killed and fails; every CI job has a time limit |
| Every CI run built from cold: a cache is read only on its own branch or the default one | The Rust cache key follows `rust-toolchain.toml`, so it is saved again when the toolchain changes |
| App and Files test processes exited 0 mid-run — no summary, a failure already printed — and the gate passed them | The gate judges each `swift test` by its report: any `✘`, or a run that never prints its summary, blocks |

A Windows commit runs `linux` and `desktop`: source and boundary checks, Rust
format, Clippy, the workspace build and tests, and the GPUI host. It needs
Rust and Python.

The `apple` job refuses an Xcode other than the one `.xcode-version` names,
then runs the Apple services' tests (`swift test --package-path apple`). No
test there reaches the system keychain. The installer regression invokes
the real installer in a disposable repository and verifies that a failing
checker prevents an actual commit.

Hook files alone do not enable a hook. Verify installation with
`git config --show-origin --get core.hooksPath` (expected `.githooks`) and
`git config --get cordis.python` (expected the installed Python interpreter).
Rerun the installer if either setting is absent; Git does not transfer local
hook configuration when cloning a repository.

A Linux commit runs the same `linux` job, which needs CJK fonts for the
shaping tests. The fuzz job replays stored regressions, then runs every
target for `CORDIS_FUZZ_SECONDS`. It needs nightly Rust and cargo-fuzz.

A local pass counts only on the pinned compilers. Both are pinned in the
repository: `rust-toolchain.toml` (cargo obeys it here and on CI) and
`.xcode-version` (the Apple gate checks the selected Xcode against it). To
move to a new compiler, change the file. The gate compares the version only,
not the build.

A `swift test` process has exited 0 when a test pulled an AppKit event and
the run loop of Swift's async `main` returned early. The gate no longer takes
a status of 0 on trust: a `✘` or a missing summary blocks.

Hardware performance is informational and never a CI gate. Windows cannot
compile Apple SDK code, so a pass on a Mac is not a Windows pass, and a pass
on Windows is not an `apple` pass. Hooks are clone-local and Git permits
bypassing them. No finite test suite can guarantee that every future bug or
timing failure is caught.

The previous failures were audited against Actions runs `37377445785`,
`37377743691`, `37378205043`, `37379991882`, `37485933247`, `37487016190`,
`37497642545`, and `37499894605`; final pre-change runs `37502306496` and
`37502306762` passed. The checks preserve the assertions rather than skipping
the tests that failed.
