"""Shared CI/pre-commit gate. Checks fail closed; no automatic fixes or retries."""
import argparse
import ast
import hashlib
import os
from pathlib import Path
import re
import subprocess
import sys
import threading
import time
import queue

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / ".check-deps"))


def run(*command, capture=False, cwd=None, env=None):
    command = list(map(str, command))
    print("+ " + " ".join(map(str, command)), flush=True)
    if not capture:
        stream(command, cwd=cwd, env=env)
        return None
    return subprocess.run(command, cwd=cwd or ROOT, check=True, env=env,
                          text=True, encoding="utf-8", errors="replace", stdout=subprocess.PIPE).stdout


# A command that prints nothing this long is stuck, not slow: two gates once
# sat for eighty minutes on each other's windows, and a CI simulator run for
# ninety, with no line printed.
SILENCE_MINUTES = 10


def stream(command: list[str], cwd=None, env=None) -> str:
    """Run `command`, shown as it runs; its output, or an error once it has
    failed or gone silent."""
    started = time.monotonic()
    lines = []
    with subprocess.Popen(command, cwd=cwd or ROOT, env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                          text=True, encoding="utf-8", errors="replace") as process:
        heard = queue.Queue()
        threading.Thread(target=lambda: [heard.put(line) for line in process.stdout] + [heard.put(None)],
                         daemon=True).start()
        while True:
            try:
                line = heard.get(timeout=SILENCE_MINUTES * 60)
            except queue.Empty:
                process.kill()
                raise RuntimeError(f"{' '.join(command)} printed nothing for {SILENCE_MINUTES} minutes.")
            if line is None:
                break
            print(line, end="", flush=True)
            lines.append(line)
    took(started)
    if process.returncode:
        raise subprocess.CalledProcessError(process.returncode, command)
    return "".join(lines)


def took(started: float) -> None:
    """Where a slow gate spends its time, without a second run to find out."""
    seconds = time.monotonic() - started
    if seconds >= 5:
        print(f"  ({seconds:.0f}s)", flush=True)


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


def staged_clean():
    # Reject partial staging instead of testing code different from the index.
    run("git", "diff", "--exit-code", "--quiet")
    untracked = run("git", "ls-files", "--others", "--exclude-standard", capture=True)
    require(not untracked.strip(), "Stage new files before committing:\n" + untracked)
    run("git", "diff", "--cached", "--check")
    return run("git", "write-tree", capture=True).strip()


def renderer_boundaries(root=ROOT):
    # The Apple services draw no terminal: no second atlas, shader or grid
    # painter beside the shared renderer. Keep this executable beside other seams.
    for path in (root / "apple").rglob("*.swift"):
        if ".build" in path.parts:
            continue
        source = path.read_text(encoding="utf-8")
        forbidden = r"\b(?:GlyphAtlas|RowPictureCache|MTLRenderPipelineDescriptor|MTLRenderCommandEncoder|MTLCommandQueue|CTLineDraw)\b"
        require(not re.search(forbidden, source), f"Renderer boundary violation: {path}")
        require(not re.search(r"^\s*import Metal(?:Kit)?\s*$", source, re.M),
                f"Renderer boundary violation: {path}")


def source_checks():
    renderer_boundaries(ROOT)
    try:
        import yaml
    except ImportError as error:
        raise RuntimeError("Install check dependencies: python scripts/install-hooks.py") from error
    run("git", "diff", "--check")
    for path in (ROOT / ".github/workflows").glob("*.yml"):
        try:
            yaml.safe_load(path.read_text(encoding="utf-8"))
        except yaml.YAMLError as error:
            raise RuntimeError(f"Invalid workflow YAML: {path}: {error}") from error
    print("Specification SHA256: " + hashlib.sha256(
        (ROOT / ".claude/notes/remote-platform-spec.md").read_bytes()).hexdigest(), flush=True)
    for path in (ROOT / "scripts").glob("*.py"):
        ast.parse(path.read_text(encoding="utf-8"), filename=str(path))
    # One dialog path: the GPUI host's. The Apple services ask nothing.
    for path in (ROOT / "apple").rglob("*.swift"):
        if ".build" in path.parts:
            continue
        require(not re.search(r"UIAlertController|NSAlert\b", path.read_text(encoding="utf-8")),
                f"Dialog boundary violation: {path}")
    ui_boundaries(ROOT)


def ui_boundaries(root=ROOT):
    # Chrome paints no window and no platform service: `crates/tether-ui`
    # names none of the window and platform APIs below. `desktop/` owns both
    # (Decisions/0022).
    forbidden = (
        "open_window",
        "gpui_platform",
        "NSPanel",
        "NSWindow",
        "CKContainer",
        "SecItem",
        "UIAlertController",
        "NSAlert",
    )
    for path in (root / "crates/tether-ui").rglob("*.rs"):
        source = path.read_text(encoding="utf-8")
        for word in forbidden:
            require(word not in source, f"UI boundary violation: {path}: {word}")
    # The host names no plugin: the built-in ones are registered in one
    # file and reach the window through `tether-plugin` like any other.
    builtins = root / "desktop/src/builtins.rs"
    for path in (root / "desktop/src").rglob("*.rs"):
        if path == builtins:
            continue
        for number, line in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
            require(not re.search(
                r"tether_plugin_ports|\bPorts\b|dev\.tether\.ports"
                r"|tether_plugin_tmux|dev\.tether\.tmux"
                r"|tether_plugin_files|dev\.tether\.files", line),
                    f"Plugin boundary violation: {path}:{number}")
    # Outside `desktop/src/platform/` the host names no AppKit or Win32 API:
    # none of the words below, and only these are checked. `std::os::unix`
    # still appears outside it: Unix file modes behind `cfg(unix)`, and
    # `file_edit.rs`, which is compiled on a Mac alone.
    platform = root / "desktop/src/platform"
    for path in (root / "desktop/src").rglob("*.rs"):
        if platform in path.parents:
            continue
        source = path.read_text(encoding="utf-8")
        for word in ("objc2", "NSView", "NSWindow", "CAMetalLayer", "HWND", "windows::"):
            require(word not in source, f"platform API outside desktop/src/platform: {path}: {word}")


def common():
    run(sys.executable, "scripts/test-check.py")
    source_checks()
    if sys.platform.startswith("linux"):
        languages = run("fc-match", "--format=%{lang}", ":lang=zh-cn", capture=True)
        require("zh" in languages, "Install fonts-dejavu-core and fonts-noto-cjk before checking.")
    run("cargo", "fmt", "--all", "--check")
    # Clippy over every target compiles the whole workspace at once (what
    # once caught two calls to functions that no longer existed); the tests
    # build what they link. A separate full build added a minute and nothing.
    run("cargo", "clippy", "--locked", "--workspace", "--all-targets", "--", "-D", "warnings")
    run("cargo", "test", "--locked", "--workspace")
    dependency_boundaries()


def dependency_boundaries():
    # Default features. tether-ui's gpui feature stays off, so this compile
    # does not include the UI toolkit. The pairs fail if a layer reaches
    # into another: chrome into the renderer, the renderer into chrome.
    for crate, backend in (("tether-terminal", "russh"), ("tether-local", "russh"),
                           ("tether-ssh", "portable-pty"),
                           ("tether-ui", "wgpu"), ("tether-ui", "russh"),
                           ("tether-ui", "tether-render"), ("tether-ui", "tether-terminal"),
                           ("tether-render", "gpui"), ("tether-render", "tether-ui"),
                           ("tether-terminal", "gpui"), ("tether-terminal", "tether-ui"),
                           ("tether-ffi", "gpui"), ("tether-ffi", "tether-ui"),
                           ("tether-desktop", "gpui"),
                           # The plugin contract is data: no toolkit, no runtime, no SDK.
                           ("tether-plugin", "gpui"), ("tether-plugin", "tokio"),
                           ("tether-plugin", "tether-ffi"),
                           # A plugin reaches the host only through the contract.
                           ("tether-plugin-ports", "gpui"), ("tether-plugin-ports", "tokio"),
                           ("tether-plugin-ports", "tether-ffi"), ("tether-plugin-ports", "russh"),
                           ("tether-plugin-ports", "tether-desktop"),
                           ("tether-plugin-tmux", "gpui"), ("tether-plugin-tmux", "tokio"),
                           ("tether-plugin-tmux", "tether-ffi"), ("tether-plugin-tmux", "russh"),
                           ("tether-plugin-tmux", "tether-desktop"),
                           ("tether-plugin-files", "gpui"), ("tether-plugin-files", "tokio"),
                           ("tether-plugin-files", "tether-ffi"), ("tether-plugin-files", "russh"),
                           ("tether-plugin-files", "tether-desktop")):
        require(backend not in run("cargo", "tree", "--locked", "-p", crate, capture=True),
                f"{crate} reaches forbidden backend {backend}")
    # The feature is not compiled here. The tree still has to stay in its layer:
    # GPUI for chrome, and not the terminal renderer or the window backend.
    featured = run("cargo", "tree", "--locked", "-p", "tether-ui", "--features", "gpui",
                   capture=True)
    require("gpui v" in featured, "tether-ui gpui feature does not reach its UI toolkit")
    # The platform crates open windows. Chrome compiles without any of them.
    for backend in ("wgpu", "russh", "tether-render", "tether-terminal", "gpui_platform",
                    "gpui_macos", "gpui_windows", "gpui_linux", "portable-pty"):
        require(backend not in featured, f"tether-ui gpui feature reaches {backend}")
    # Files paints its inspector. The feature may reach GPUI. It still does
    # not reach the SDK, SSH, or the host.
    drawn = run("cargo", "tree", "--locked", "-p", "tether-plugin-files", "--features", "gpui",
                capture=True)
    require("gpui v" in drawn, "tether-plugin-files gpui feature does not reach its UI toolkit")
    for backend in ("russh", "tether-ffi", "tether-desktop"):
        require(backend not in drawn, f"tether-plugin-files gpui feature reaches {backend}")


def desktop():
    # The GPUI host and the chrome's click tests. Nothing else compiles
    # `--features gui`, so a GPUI release that moved an API breaks here.
    run("cargo", "clippy", "--locked", "-p", "tether-desktop", "--features", "gui",
        "--all-targets", "--", "-D", "warnings")
    # Clippy on the host does not lint these crates. The draw feature and
    # the painted inspector stay out of the default workspace compile.
    run("cargo", "clippy", "--locked", "-p", "tether-plugin", "--features", "draw",
        "--all-targets", "--", "-D", "warnings")
    run("cargo", "clippy", "--locked", "-p", "tether-plugin-files", "--features", "gpui",
        "--all-targets", "--", "-D", "warnings")
    # The page runner stays off the commit-gate compile. This job runs it.
    run("cargo", "test", "--locked", "-p", "tether-desktop", "--features", "web", "--lib")
    # Native page caching and plugin task teardown use the GUI configuration.
    run("cargo", "test", "--locked", "-p", "tether-desktop", "--features", "gui", "--lib", "--bins")
    run("cargo", "test", "--locked", "-p", "tether-ui", "--features", "test-support")


def gpui_release():
    # Red when Zed has shipped a stable release GPUI is not at yet.
    # `scripts/bump-gpui.py` moves it; `desktop` then proves the move.
    run(sys.executable, ROOT / "scripts/bump-gpui.py", "--check")


def require_test_report(output: str) -> None:
    """The exit status alone is not the verdict. The app's test process has
    ended mid-run with status 0 — 398 tests started, no summary, a failure
    already printed — and the gate passed it."""
    failed = re.search(r"^\s*✘ |Executed \d+ tests?, with [1-9]\d* failures?", output, re.M)
    require(not failed, "A test failed: " + (failed.group(0).strip() if failed else ""))
    started = "◇ Test " in output
    summarized = re.search(r"^\s*✔ Test run with \d+ tests?", output, re.M)
    require(not started or summarized, "The test run ended before reporting; its status cannot be trusted.")
    require(started or "Executed " in output, "No test ran.")


def swift_test(*args: str, env: dict) -> None:
    """`swift test`, judged on what it reported.

    Indexing and full DWARF are for a debugger. The gate never reads either,
    and they are most of the build.
    """
    command = ["swift", "test", "--disable-index-store", "-debug-info-format", "none", *args]
    print("+ " + " ".join(command), flush=True)
    require_test_report(stream(command, env=env))


def require_pinned_xcode():
    """A pass on another compiler proves nothing: CI's Xcode 26.6 could not
    type-check a test that Xcode 27.1 compiled. CI selects the same file."""
    pinned = (ROOT / ".xcode-version").read_text(encoding="utf-8").strip()
    selected = run("xcodebuild", "-version", capture=True).splitlines()[0].removeprefix("Xcode ").strip()
    require(selected == pinned,
            f"Xcode {selected} is selected; CI builds with Xcode {pinned} (.xcode-version). "
            "Select that Xcode, or change .xcode-version so CI moves with you.")


def apple():
    # The Apple services the GPUI host embeds on a Mac (`apple/`).
    require_pinned_xcode()
    swift_test("--package-path", "apple", env=dict(os.environ))


def fuzz():
    """Every recorded crash replayed, then a short pass per target. The night's
    long run sets TETHER_FUZZ_SECONDS; finding something new is its job."""
    seconds = os.environ.get("TETHER_FUZZ_SECONDS", "10")
    run("bash", "scripts/fuzz-targets.sh", "--seconds", seconds)


# A CI job is one of these, and runs nothing else (test-check.py holds the
# workflows to it). A commit runs the job that is one workspace build.
# `apple` (the Apple services), `desktop` (the GPUI host) and `gpui-release`
# run on the Mac before a push; CI runs by hand.
JOBS = {
    "linux": lambda: common(),
    "apple": lambda: apple(),
    "fuzz": lambda: fuzz(),
    "desktop": desktop,
    "gpui-release": gpui_release,
}
# Windows runs the same workspace build and the GPUI host it also ships.
HOST_JOBS = {"darwin": ("linux",), "win32": ("linux", "desktop")}
# The one job CI runs, on a push to master (ci.yml). The rest run where
# they can: on the Mac before a push, on Windows, or with nightly Rust.
CI_JOBS = {"linux"}
LOCAL_JOBS = {"apple", "desktop", "gpui-release"}


def one_at_a_time():
    """Two gates in one checkout share its build directories, and two app
    test runs share the window server; a second one waits for nothing."""
    path = ROOT / "target" / "check.lock"
    path.parent.mkdir(exist_ok=True)
    lock = open(path, "a+")
    try:
        if sys.platform == "win32":
            import msvcrt
            msvcrt.locking(lock.fileno(), msvcrt.LK_NBLCK, 1)
        else:
            import fcntl
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except OSError:
        raise RuntimeError("Another check is already running in this checkout.")
    return lock


def main():
    held = one_at_a_time()  # released when the process ends
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--staged", action="store_true")
    parser.add_argument("--job", choices=sorted(JOBS), action="append",
                        help="the CI job to run; repeatable. Default: every job this host can run")
    args = parser.parse_args()
    if args.staged:
        checked_tree = staged_clean()
    jobs = args.job or HOST_JOBS.get(sys.platform, ("linux",))
    for job in jobs:
        print(f"== job {job}", flush=True)
        JOBS[job]()
    if args.staged:
        require(staged_clean() == checked_tree, "The staged tree changed during validation; run the checks again.")
    local = sorted(LOCAL_JOBS - set(jobs))
    print("PASS: " + ", ".join(jobs) + "."
          + (" Before a push, on this Mac: " + ", ".join(local) + "." if local else ""))


if __name__ == "__main__":
    try:
        main()
    except (RuntimeError, OSError, SyntaxError, subprocess.CalledProcessError) as error:
        print(f"BLOCKED: {error}", file=sys.stderr)
        sys.exit(1)
