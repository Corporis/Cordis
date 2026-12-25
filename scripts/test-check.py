"""Negative controls for the commit gate, in disposable Git repositories."""
import importlib.util
import os
import re
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parent.parent
spec = importlib.util.spec_from_file_location("gate", ROOT / "scripts/check.py")
gate = importlib.util.module_from_spec(spec)
spec.loader.exec_module(gate)

class GateTests(unittest.TestCase):
    def setUp(self):
        # Hooks can export the parent's index/repository; fixtures must never use it.
        environment = {key: value for key, value in os.environ.items()
                       if key not in ("GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_COMMON_DIR",
                                      "GIT_OBJECT_DIRECTORY", "GIT_ALTERNATE_OBJECT_DIRECTORIES", "GIT_PREFIX")}
        self.environment = patch.dict(os.environ, environment, clear=True)
        self.environment.start()
        self.temp = tempfile.TemporaryDirectory()
        self.root = Path(self.temp.name)
        self.git("init", "--quiet")

    def tearDown(self):
        # Git objects are read-only on Windows.
        def writable(function, path, error):
            Path(path).chmod(0o700)
            function(path)
        shutil.rmtree(self.root, onerror=writable)
        self.temp.cleanup()
        self.environment.stop()

    def git(self, *args, check=True):
        return subprocess.run(["git", *args], cwd=self.root, check=check,
                              capture_output=True, text=True)

    def test_native_terminal_cannot_reintroduce_a_renderer(self):
        source = self.root / "apple/Sources/CordisDesktopServices"
        source.mkdir(parents=True)
        path = source / "TerminalView.swift"
        for text in ("import MetalKit", "let pipeline = MTLRenderPipelineDescriptor()"):
            path.write_text(text)
            with self.assertRaises(RuntimeError):
                gate.renderer_boundaries(self.root)
        path.write_text("import QuartzCore\nlet layer = CAMetalLayer()")
        gate.renderer_boundaries(self.root)

    def test_the_files_extension_exports_one_entry_point(self):
        library = self.root / "desktop/file-provider/src/lib.rs"
        library.parent.mkdir(parents=True)
        entry = '#[unsafe(no_mangle)]\npub unsafe extern "C" fn cordis_file_provider_v1() {}\n'
        library.write_text(entry, encoding="utf-8")
        gate.one_files_entry_point(self.root)
        library.write_text(entry + '#[unsafe(no_mangle)]\npub extern "C" fn another() {}\n',
                           encoding="utf-8")
        with self.assertRaisesRegex(RuntimeError, "another"):
            gate.one_files_entry_point(self.root)

    def test_cjk_preflight_uses_a_supported_language_tag(self):
        def command(*args, **kwargs):
            if args[0] == "fc-match":
                self.assertEqual(args[-1], ":lang=zh-cn")
                return "en|zh-cn|zh-tw"
            return ""
        with patch.object(gate.sys, "platform", "linux"), patch.object(gate, "source_checks"), patch.object(gate, "dependency_boundaries"), patch.object(gate, "run", side_effect=command):
            gate.common()

    def test_missing_cjk_font_blocks(self):
        with patch.object(gate.sys, "platform", "linux"), patch.object(gate, "source_checks"), patch.object(gate, "dependency_boundaries"), patch.object(gate, "run", return_value="en|fr"):
            with self.assertRaisesRegex(RuntimeError, "fonts-noto-cjk"):
                gate.common()

    @staticmethod
    def trees(painted="gpui v0.2.2", core="plain", view=None, crate=None, tree=None):
        """`cargo tree` as the gate sees it: what paints reaches `painted`,
        the embeddable view `view` (`painted` by default), the rest `core`;
        `crate`, when named, answers `tree` instead."""
        def command(*args, **kwargs):
            if crate is not None and crate in args:
                return tree
            if view is not None and "cordis-view" in args:
                return view
            return painted if any(name in args for name in gate.GPUI_CRATES) else core
        return command

    def test_what_paints_has_to_reach_gpui_and_open_no_window(self):
        with patch.object(gate, "run", side_effect=self.trees("gpui v0.2.2 (https://github.com/zed-industries/zed?tag=v1.27.0)")):
            gate.dependency_boundaries()
        with patch.object(gate, "run", side_effect=self.trees("nothing")):
            with self.assertRaisesRegex(RuntimeError, "does not reach"):
                gate.dependency_boundaries()
        with patch.object(gate, "run", side_effect=self.trees("gpui v0.2.2\nwgpu v30")):
            with self.assertRaisesRegex(RuntimeError, "cordis-ui-gpui reaches wgpu"):
                gate.dependency_boundaries()
        with patch.object(gate, "run", side_effect=self.trees("gpui v0.2.2\ngpui_macos v0.1.0")):
            with self.assertRaisesRegex(RuntimeError, "reaches gpui_macos"):
                gate.dependency_boundaries()

    def test_the_core_links_no_toolkit(self):
        for crate in ("cordis-ui", "cordis-desktop-core", "cordis-plugin-files-core"):
            with patch.object(gate, "run", side_effect=self.trees(crate=crate, tree="gpui v0.2.2")):
                with self.assertRaisesRegex(RuntimeError, f"{crate} reaches forbidden backend gpui"):
                    gate.dependency_boundaries()

    def test_the_embeddable_terminal_reaches_no_plugin_contract(self):
        with patch.object(gate, "run", side_effect=self.trees(view="gpui v0.2.2\ncordis-plugin v0.1.0")):
            with self.assertRaisesRegex(RuntimeError, "cordis-view reaches cordis-plugin"):
                gate.dependency_boundaries()

    def test_a_layer_reaching_a_forbidden_backend_blocks(self):
        with patch.object(gate, "run", side_effect=self.trees(crate="cordis-local", tree="russh v0.63")):
            with self.assertRaisesRegex(RuntimeError, "cordis-local reaches forbidden backend russh"):
                gate.dependency_boundaries()

    def test_gpui_moves_every_line_to_the_commit_of_one_stable_release(self):
        import importlib.util
        spec = importlib.util.spec_from_file_location("bump", Path(__file__).with_name("bump-gpui.py"))
        bump = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(bump)
        old, new = "a" * 40, "b" * 40
        line = '{} = {{ git = "https://github.com/zed-industries/gpui", rev = "{}"{} }}\n'
        manifest = "# (Decisions/0022): Zed v1.33.0. More.\n" + "".join((
            line.format("gpui", old, ", default-features = false"),
            line.format("gpui_platform", old, ""),
            line.format("gpui_ios", old, ""),
            line.format("gpui_wgpu", old, ""),
        ))
        self.assertEqual((bump.pinned(manifest), bump.revision(manifest)), ("v1.33.0", old))
        moved = bump.moved(manifest, "v1.34.1", new)
        self.assertEqual((bump.pinned(moved), bump.revision(moved)), ("v1.34.1", new))
        self.assertIn("default-features = false", moved)
        self.assertIn("v1.34.1. More.", moved)
        for tag, commit in (("v1.34.0-pre", new), ("v1.34.0", "main")):
            with self.assertRaises(RuntimeError):
                bump.moved(manifest, tag, commit)
        for broken in (
            manifest.replace(old, new, 1),
            manifest.rsplit("gpui_ios", 1)[0],
            manifest.split("\n", 1)[1],
        ):
            with self.assertRaises(RuntimeError):
                bump.pinned(broken)
        self.assertGreater(bump.version("v1.28.0"), bump.version("v1.27.10"))

    def test_unstaged_content_blocks(self):
        path = self.root / "example.txt"
        path.write_text("staged\n")
        self.git("add", ".")
        path.write_text("unstaged\n")
        with patch.object(gate, "ROOT", self.root):
            with self.assertRaises(subprocess.CalledProcessError):
                gate.staged_clean()

    def test_new_untracked_content_blocks(self):
        (self.root / "example.txt").write_text("new\n")
        with patch.object(gate, "ROOT", self.root):
            with self.assertRaises(RuntimeError):
                gate.staged_clean()

    def test_staged_whitespace_blocks(self):
        (self.root / "example.txt").write_text("invalid  \n")
        self.git("add", ".")
        with patch.object(gate, "ROOT", self.root):
            with self.assertRaises(subprocess.CalledProcessError):
                gate.staged_clean()

    def test_clean_index_passes(self):
        (self.root / "example.txt").write_text("valid\n")
        self.git("add", ".")
        with patch.object(gate, "ROOT", self.root):
            gate.staged_clean()

    def test_failed_command_propagates(self):
        with patch.object(gate, "ROOT", self.root):
            with self.assertRaises(subprocess.CalledProcessError) as result:
                gate.run(sys.executable, "-c", "raise SystemExit(17)")
            self.assertEqual(result.exception.returncode, 17)

    def test_missing_tool_blocks(self):
        with patch.object(gate, "ROOT", self.root):
            with self.assertRaises(OSError):
                gate.run("cordis-intentionally-missing-check-tool")

    def test_changed_index_has_different_validation_identity(self):
        path = self.root / "example.txt"
        path.write_text("before\n")
        self.git("add", ".")
        with patch.object(gate, "ROOT", self.root):
            before = gate.staged_clean()
            path.write_text("after\n")
            self.git("add", ".")
            self.assertNotEqual(before, gate.staged_clean())

    def apple_commands(self, xcode):
        """Runs the Apple gate with every command recorded, not executed."""
        calls = []

        def command(*args, **kwargs):
            calls.append((args, kwargs.get("env")))
            return f"Xcode {xcode}\nBuild version 27A9275\n" if args[:2] == ("xcodebuild", "-version") else ""
        (self.root / ".xcode-version").write_text("27.1\n")
        def tests(*args, env):
            calls.append((("swift", "test", *args), env))
        with patch.object(gate, "ROOT", self.root), patch.object(gate, "run", side_effect=command), \
                patch.object(gate, "swift_test", side_effect=tests):
            gate.apple()
        return calls

    def test_ci_is_setup_and_the_commit_hooks(self):
        # What CI runs and what a commit runs drifted apart once: a phone test
        # lived only in a workflow. A job may set its machine up, and then
        # runs prek, and nothing else.
        setup = re.compile(r"rustup |sudo apt-get ")
        seen = set()
        for path in sorted((ROOT / ".github/workflows").glob("*.yml")):
            jobs = path.read_text(encoding="utf-8").split("\njobs:\n")[1]
            for name, body in re.findall(r"^  ([\w-]+):\n((?:(?:    .*)?\n)+)", jobs + "\n", re.M):
                self.assertEqual(len(re.findall(r"uses: j178/prek-action@[0-9a-f]{40} ", body)), 1,
                                 f"{path.name} {name} runs prek once")
                self.assertNotIn("extra-args", body, f"{path.name} {name} runs every hook")
                for command in re.findall(r"run: (?:\|\n((?:          .*\n)+)|(.*))", body):
                    for line in "".join(command).strip().splitlines():
                        self.assertRegex(line.strip(), f"^(?:{setup.pattern})",
                                         f"{path.name} {name} runs outside the gate")
                seen.add(name)
        self.assertEqual(seen, gate.CI_JOBS, "CI runs exactly CI_JOBS")
        # CI is Linux, where the hook's default is that job.
        self.assertEqual(set(gate.HOST_JOBS.get("linux", ("linux",))), gate.CI_JOBS)

    def test_another_xcode_blocks_before_anything_compiles(self):
        # CI's Xcode 26.6 failed to type-check a test Xcode 27.1 compiled.
        with self.assertRaisesRegex(RuntimeError, r"\.xcode-version"):
            self.apple_commands("26.6")

    def test_the_apple_job_tests_the_apple_services(self):
        calls = self.apple_commands("27.1")
        self.assertIn(("swift", "test", "--package-path", "apple"), [args for args, _ in calls])

    def test_a_test_run_must_finish_and_pass(self):
        finished = '◇ Test "a" started.\n✔ Test "a" passed.\n✔ Test run with 1 test in 1 suite passed.\n'
        gate.require_test_report(finished)
        gate.require_test_report("\t Executed 3 tests, with 0 failures (0 unexpected)\n")
        # The process ended mid-run with status 0: 398 started, no summary.
        with self.assertRaisesRegex(RuntimeError, "ended before"):
            gate.require_test_report('◇ Test "a" started.\n✔ Test "a" passed.\n◇ Test "b" started.\n')
        # A failure is a failure whatever the status said.
        with self.assertRaisesRegex(RuntimeError, "failed"):
            gate.require_test_report(finished + '✘ Test "b" recorded an issue\n')
        with self.assertRaisesRegex(RuntimeError, "failed"):
            gate.require_test_report("\t Executed 3 tests, with 1 failure (0 unexpected)\n")

    def test_failed_checker_really_prevents_git_commit(self):
        prek = shutil.which("prek")
        self.assertIsNotNone(prek, "Install prek: https://prek.j178.dev")
        shutil.copyfile(ROOT / ".pre-commit-config.yaml", self.root / ".pre-commit-config.yaml")
        (self.root / "scripts").mkdir()
        (self.root / "scripts/check.py").write_text(
            "from pathlib import Path\nPath('.git/checker-ran').touch()\nraise SystemExit(23)\n")
        # Exercise the real installation: setting the configuration by hand
        # used to leave it completely untested.
        subprocess.run([prek, "install"], cwd=self.root, check=True, capture_output=True, text=True)
        self.git("add", ".")
        result = self.git("-c", "user.name=Gate Test", "-c", "user.email=gate@example.invalid",
                          "-c", "commit.gpgsign=false", "commit", "-m", "must be blocked", check=False)
        self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertTrue((self.root / ".git/checker-ran").exists(), result.stdout + result.stderr)
        self.assertNotEqual(self.git("rev-parse", "--verify", "HEAD", check=False).returncode, 0)


if __name__ == "__main__":
    unittest.main()
