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
    one_files_entry_point(ROOT)


def one_files_entry_point(root=ROOT):
    # The Files extension reaches its Rust through one C entry point, and the
    # free for its reply (Decisions/0037): nothing else is exported.
    exported = set()
    for path in (root / "desktop/file-provider").rglob("*.rs"):
        exported |= set(re.findall(r"no_mangle\)\]\s*pub\s+(?:unsafe\s+)?extern\s+\"C\"\s+fn\s+(\w+)",
                                   path.read_text(encoding="utf-8")))
    require(exported <= {"cordis_file_provider_v1", "cordis_file_provider_free"},
            f"Files extension exports more than its entry point: {sorted(exported)}")


def ui_boundaries(root=ROOT):
    # Chrome paints no window and no platform service: neither its data
    # (`crates/cordis-ui`) nor its painter (`crates/cordis-ui-gpui`) names
    # the window and platform APIs below. `desktop/` owns both (Decisions/0022).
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
    chrome = [*(root / "crates/cordis-ui").rglob("*.rs"),
              *(root / "crates/cordis-ui-gpui").rglob("*.rs")]
    for path in chrome:
        source = path.read_text(encoding="utf-8")
        for word in forbidden:
            require(word not in source, f"UI boundary violation: {path}: {word}")
        # Nor does it name a plugin: a heading or a label is the host's to give.
        # Tests may, as sample data.
        shipped = "" if path.name == "tests.rs" else source.split("#[cfg(test)]")[0]
        require(not re.search(r'"(?i:tmux|ports|files)"|dev\.cordis\.(tmux|ports|files)', shipped),
                f"Plugin boundary violation: {path}")
    # The host names no plugin: the built-in ones are registered in one
    # file and reach the window through `cordis-plugin` like any other.
    builtins = root / "desktop/src/builtins.rs"
    host = [*(root / "desktop/src").rglob("*.rs"), *(root / "desktop/core/src").rglob("*.rs")]
    for path in host:
        if path == builtins:
            continue
        for number, line in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
            require(not re.search(
                r"cordis_plugin_ports|\bPorts\b|dev\.cordis\.ports"
                r"|cordis_plugin_tmux|dev\.cordis\.tmux"
                r"|cordis_plugin_files|dev\.cordis\.files", line),
                    f"Plugin boundary violation: {path}:{number}")
    web_host_names_no_plugin(root)
    # Outside `desktop/src/platform/` the host names no AppKit or Win32 API:
    # none of the words below, and only these are checked. Platform-specific
    # standard library extensions remain available under their target cfg.
    platform = root / "desktop/src/platform"
    for path in host:
        if platform in path.parents:
            continue
        source = path.read_text(encoding="utf-8").replace("os::windows::", "")
        for word in ("objc2", "NSView", "NSWindow", "CAMetalLayer", "HWND", "windows::"):
            require(word not in source, f"platform API outside desktop/src/platform: {path}: {word}")


# Schemes the system, the network or Cordis itself answer. Any other scheme
# in the web host is a package's own, and the host serves every package
# alike (Decisions/0030); tests use `example…` and `test` for one.
HOST_SCHEMES = {"about", "data", "file", "ftp", "http", "https", "javascript", "plugin", "smb",
                "ssh", "cordis", "ws", "wss"}


def web_host_names_no_plugin(root=ROOT):
    paths = [*(root / "desktop/core/src/web_plugins").rglob("*.rs"),
             *(root / "desktop/src/plugin_host").rglob("*.rs"),
             root / "desktop/src/platform/mac.rs"]
    for path in paths:
        if not path.is_file():
            continue
        for number, line in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
            for scheme in re.findall(r'"([A-Za-z][A-Za-z0-9+.-]*)://', line):
                scheme = scheme.lower()
                require(scheme in HOST_SCHEMES or scheme == "test" or scheme.startswith("example"),
                        f"Plugin named in the web host: {path}:{number}: {scheme}://")


def common():
    run(sys.executable, "scripts/test-check.py")
    source_checks()
    if sys.platform.startswith("linux"):
        languages = run("fc-match", "--format=%{lang}", ":lang=zh-cn", capture=True)
        require("zh" in languages, "Install fonts-dejavu-core and fonts-noto-cjk before checking.")
    run("cargo", "fmt", "--all", "--check")
    # Clippy over every target compiles the core at once (what once caught
    # two calls to functions that no longer existed); the tests build what
    # they link. The GPUI crates are the `desktop` job's: this one, CI's,
    # compiles no UI toolkit.
    core = ["--workspace", *(arg for crate in GPUI_CRATES for arg in ("--exclude", crate))]
    run("cargo", "clippy", "--locked", *core, "--all-targets", "--", "-D", "warnings")
    run("cargo", "test", "--locked", *core)
    dependency_boundaries()


# What paints with GPUI. Everything else in the workspace links no UI toolkit.
GPUI_CRATES = ("cordis-ui-gpui", "cordis-plugin-draw", "cordis-plugin-files", "cordis-view",
               "cordis-desktop")


def dependency_boundaries():
    # The core links no UI toolkit; only the GPUI crates paint. The pairs
    # fail if a layer reaches into another: chrome into the renderer, the
    # renderer into chrome, a plugin past its contract.
    for crate, backend in (("cordis-terminal", "russh"), ("cordis-local", "russh"),
                           ("cordis-ssh", "portable-pty"),
                           ("cordis-render", "gpui"), ("cordis-render", "cordis-ui"),
                           ("cordis-terminal", "gpui"), ("cordis-terminal", "cordis-ui"),
                           ("cordis-core", "gpui"), ("cordis-core", "cordis-ui"),
                           ("cordis-core", "cordis-render"), ("cordis-core", "wgpu"),
                           # Chrome as data: no toolkit, renderer or SSH.
                           ("cordis-ui", "gpui"), ("cordis-ui", "wgpu"), ("cordis-ui", "russh"),
                           ("cordis-ui", "cordis-render"), ("cordis-ui", "cordis-terminal"),
                           # What the desktop decides draws nothing.
                           ("cordis-desktop-core", "gpui"), ("cordis-desktop-core", "cordis-view"),
                           ("cordis-desktop-core", "cordis-render"),
                           # The Files extension's library paints nothing.
                           ("cordis-file-provider", "gpui"), ("cordis-file-provider", "wgpu"),
                           # The plugin contract is data: no toolkit, no runtime, no SDK.
                           ("cordis-plugin", "gpui"), ("cordis-plugin", "tokio"),
                           ("cordis-plugin", "cordis-core"),
                           # A plugin reaches the host only through the contract.
                           ("cordis-plugin-ports", "gpui"), ("cordis-plugin-ports", "tokio"),
                           ("cordis-plugin-ports", "cordis-core"), ("cordis-plugin-ports", "russh"),
                           ("cordis-plugin-ports", "cordis-desktop"),
                           ("cordis-plugin-tmux", "gpui"), ("cordis-plugin-tmux", "tokio"),
                           ("cordis-plugin-tmux", "cordis-core"), ("cordis-plugin-tmux", "russh"),
                           ("cordis-plugin-tmux", "cordis-desktop"),
                           ("cordis-plugin-files-core", "gpui"), ("cordis-plugin-files-core", "tokio"),
                           ("cordis-plugin-files-core", "cordis-core"),
                           ("cordis-plugin-files-core", "russh"),
                           ("cordis-plugin-files-core", "cordis-desktop")):
        require(backend not in run("cargo", "tree", "--locked", "-p", crate, capture=True),
                f"{crate} reaches forbidden backend {backend}")
    # What paints reaches GPUI, and still opens no window: not the platform
    # crates, the terminal renderer, SSH or the host.
    for crate, forbidden in (
            ("cordis-ui-gpui", ("wgpu", "russh", "cordis-render", "cordis-terminal",
                                "portable-pty")),
            ("cordis-plugin-draw", ("cordis-core", "cordis-desktop")),
            ("cordis-plugin-files", ("russh", "cordis-core", "cordis-desktop"))):
        painted = run("cargo", "tree", "--locked", "-p", crate, capture=True)
        require("gpui v" in painted, f"{crate} does not reach its UI toolkit")
        for backend in (*forbidden, "gpui_platform", "gpui_macos", "gpui_windows", "gpui_linux"):
            require(backend not in painted, f"{crate} reaches {backend}")
    # The embeddable terminal reaches GPUI, and no chrome, no plugin
    # contract and no host: any GPUI program can take it.
    view = run("cargo", "tree", "--locked", "-p", "cordis-view", capture=True)
    require("gpui v" in view, "cordis-view does not reach its UI toolkit")
    for backend in ("cordis-ui", "cordis-plugin", "cordis-desktop"):
        require(backend not in view, f"cordis-view reaches {backend}")


def desktop():
    # The GPUI crates, which the `linux` job leaves out: the app, its
    # painted chrome and plugins, and the embeddable terminal with its
    # example GPUI programs (Decisions/0031). A GPUI release that moved an
    # API breaks here.
    painted = [arg for crate in GPUI_CRATES for arg in ("-p", crate)]
    run("cargo", "clippy", "--locked", *painted, "--all-targets", "--", "-D", "warnings")
    run("cargo", "test", "--locked", *painted)
    run("cargo", "test", "--locked", "-p", "cordis-ui-gpui", "--features", "test-support")
    # The off-screen snapshots are run by hand; compiling them here keeps a
    # contract change from breaking them unseen.
    run("cargo", "clippy", "--locked", "-p", "cordis-desktop", "--features", "snapshot",
        "--all-targets", "--", "-D", "warnings")


def gpui_release():
    # Red when Zed has shipped a stable release GPUI is not at yet.
    # `scripts/bump-gpui.py` moves it; `desktop` then proves the move.
    run(sys.executable, ROOT / "scripts/bump-gpui.py", "--check")


def require_test_report(output: str) -> None:
    """The exit status alone is not the verdict: a Swift test process can end
    mid-run with status 0, a failure already printed and no summary."""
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
    """A pass on another compiler proves nothing: one Xcode has failed to
    type-check a test another compiled."""
    pinned = (ROOT / ".xcode-version").read_text(encoding="utf-8").strip()
    selected = run("xcodebuild", "-version", capture=True).splitlines()[0].removeprefix("Xcode ").strip()
    require(selected == pinned,
            f"Xcode {selected} is selected; CI builds with Xcode {pinned} (.xcode-version). "
            "Select that Xcode, or change .xcode-version so CI moves with you.")


def one_library_writer(root=ROOT):
    # The desktop is the host library's one writer (Decisions/0029): the
    # Apple services open no database and write no keychain item.
    for path in (root / "apple").rglob("*.swift"):
        if ".build" in path.parts:
            continue
        text = path.read_text(encoding="utf-8")
        require(not re.search(r"\bimport SQLite3\b|\bsqlite3_|identity\.sqlite", text),
                f"Library writer violation (opens the library): {path}")
        require(not re.search(r"\bSecItem(Add|Update|Delete)\b", text),
                f"Library writer violation (writes the keychain): {path}")


def apple():
    # The Apple services the GPUI host embeds on a Mac (`apple/`).
    one_library_writer(ROOT)
    require_pinned_xcode()
    swift_test("--package-path", "apple", env=dict(os.environ))


def fuzz():
    """Every recorded crash replayed, then a short pass per target. A longer
    run sets CORDIS_FUZZ_SECONDS; finding something new is its job."""
    seconds = os.environ.get("CORDIS_FUZZ_SECONDS", "10")
    run("bash", "scripts/fuzz-targets.sh", "--seconds", seconds)


# A CI job is one of these, and runs nothing else (test-check.py holds the
# workflows to it). A commit runs the job that is one workspace build.
# `apple` (the Apple services), `desktop` (the GPUI host) and `gpui-release`
# run on the Mac before a push; CI runs `linux` only (CI_JOBS).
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
