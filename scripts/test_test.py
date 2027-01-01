"""scripts/test.py's own tests: each Rust test is in exactly one suite, as
nextest selects them, and a plan refuses what cannot run where it was asked."""
import contextlib
import importlib.util
import io
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest import mock

spec = importlib.util.spec_from_file_location("runner", Path(__file__).with_name("test.py"))
runner = importlib.util.module_from_spec(spec)
spec.loader.exec_module(runner)


def plan(*argv, where="macos"):
    """The plan for `argv` on `where`, with every tool installed and the
    screen awake unless the test says otherwise: a macOS runner has no
    Docker."""
    args = runner.argparse.Namespace(suites=list(argv), linux=False, shard=None, ci=False, dry_run=True,
                                     build_archive=None, from_archive=None, only=None)
    tools = (contextlib.nullcontext() if isinstance(runner.shutil.which, mock.Mock)
             else mock.patch.object(runner.shutil, "which", return_value="/usr/bin/tool"))
    screen = (contextlib.nullcontext() if isinstance(runner.screen_unusable, mock.Mock)
              else mock.patch.object(runner, "screen_unusable", return_value=None))
    with mock.patch.object(runner, "where_we_are", return_value=where), tools, screen:
        return runner.plan(args)


# A crate shaped like latch: its binary and the cli and worker test binaries,
# with a test in each place a suite takes from, and each test's suite.
UNIT = {
    "vault::tests::sealed": "core",
    "browser::client::tests::usage": "core",
    "browser::tests::cft::a_check": "browser",
    "browser::tests::cft::mac::a_mac_check": "browser",
    "browser::tests::camoufox::a_check": "browser",
    "browser::tests::fills::cft::a_fill": "browser",
    "browser::tests::mac::camoufox_only": "browser",
    "serve::plugins_tests::pinned::gog": "browser",
}
CLI = {
    "a_login": "core",
    "a_linux_latch_has_no_messages": "core",
    "pinned::a_browser_call": "browser",
    "scenario::a_return": "scenario",
    "lifecycle::a_managed_host": "lifecycle",
    "messages::a_search": "messages",
}
WORKER = {"a_worker_write": "sandbox"}
# On macOS, with Camoufox pinned for macOS only: the browser tests it runs.
ON_MACOS = {"browser::tests::cft::mac::a_mac_check", "browser::tests::camoufox::a_check",
            "browser::tests::mac::camoufox_only", "serve::plugins_tests::pinned::gog",
            "pinned::a_browser_call"}


def source(names):
    """`names` as tests, each in its modules."""
    tree = {}
    for name in names:
        *modules, test = name.split("::")
        node = tree
        for module in modules:
            node = node.setdefault(module, {})
        node[test] = None

    def emit(node):
        return " ".join(f"#[test] fn {key}() {{}}" if child is None else f"mod {key} {{ {emit(child)} }}"
                        for key, child in node.items())
    return emit(tree) + "\n"


class Suites(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.directory = tempfile.TemporaryDirectory()
        crate = Path(cls.directory.name) / "latch"
        (crate / "src").mkdir(parents=True)
        (crate / "tests").mkdir()
        (crate / "Cargo.toml").write_text('[package]\nname = "latch"\nversion = "0.1.0"\nedition = "2024"\n')
        (crate / "src/main.rs").write_text("fn main() {}\n" + source(UNIT))
        (crate / "tests/cli.rs").write_text(source(CLI))
        (crate / "tests/worker.rs").write_text(source(WORKER))
        subprocess.run(["cargo", "generate-lockfile", "-q"], cwd=crate, check=True)
        cls.crate = crate

    @classmethod
    def tearDownClass(cls):
        cls.directory.cleanup()

    def selected(self, suite, where):
        return self.listed(runner.filterset(suite, where))

    def listed(self, expression):
        # Its own target folder: in the container CARGO_TARGET_DIR names the
        # real build's, whose latch this stub would replace.
        env = {**os.environ, "CARGO_TARGET_DIR": str(self.crate / "target")}
        listed = subprocess.run(["cargo", "nextest", "list", "--message-format", "json", "-E", expression],
                                cwd=self.crate, check=True, capture_output=True, text=True, env=env)
        return {f"{binary['binary-name']}:{name}"
                for binary in json.loads(listed.stdout)["rust-suites"].values()
                for name, case in binary["testcases"].items()
                if case["filter-match"]["status"] == "matches"}

    @mock.patch.object(runner, "restricted", return_value=False)
    @mock.patch.object(runner, "pinned_engines", return_value={"cft": True, "camoufox": True})
    def test_only_picks_the_named_tests_in_whichever_suites_hold_them(self, *_):
        found = {suite: self.listed(runner.selection(suite, "macos", "a_check"))
                 for suite in ("core", "sandbox", "browser", "lifecycle", "scenario", "messages")}
        # An untagged browser test asked for by name runs on macOS too.
        self.assertEqual(found["browser"], {"latch:browser::tests::cft::a_check",
                                            "latch:browser::tests::camoufox::a_check"})
        self.assertFalse(any(found[suite] for suite in found if suite != "browser"))
        self.assertEqual(self.listed(runner.selection("lifecycle", "linux", "managed")),
                         {"cli:lifecycle::a_managed_host"})

    @mock.patch.object(runner, "restricted", return_value=False)
    def test_each_test_is_in_exactly_one_suite(self, _):
        expected = {}
        for binary, tests in (("latch", UNIT), ("cli", CLI), ("worker", WORKER)):
            for name, suite in tests.items():
                expected.setdefault(suite, set()).add(f"{binary}:{name}")
        for suite in ("core", "sandbox", "messages", "browser", "lifecycle", "scenario"):
            self.assertEqual(self.selected(suite, "linux"), expected.get(suite, set()), suite)

    def test_macos_runs_tagged_browser_tests_and_engines_linux_cannot(self):
        with mock.patch.object(runner, "pinned_engines", return_value={"cft": True, "camoufox": False}):
            got = {name.split(":", 1)[1] for name in self.selected("browser", "macos")}
        self.assertEqual(got, ON_MACOS)
        with mock.patch.object(runner, "pinned_engines", return_value={"cft": True, "camoufox": True}):
            got = {name.split(":", 1)[1] for name in self.selected("browser", "macos")}
        self.assertEqual(got, ON_MACOS - {"browser::tests::camoufox::a_check"})


    def test_a_restricted_ubuntu_host_runs_chromes_conformance_checks(self):
        with mock.patch.object(runner, "restricted", return_value=True):
            got = {name.split(":", 1)[1] for name in self.selected("browser", "linux")}
        self.assertEqual(got, {"browser::tests::cft::a_check", "browser::tests::cft::mac::a_mac_check"})


class Plans(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        (runner.DEV / "tests").mkdir(parents=True, exist_ok=True)

    def test_checkouts_share_only_the_pinned_engines(self):
        with tempfile.TemporaryDirectory(dir=runner.DEV / "tests") as tmp:
            home = Path(tmp)
            a, b = home / "first", home / "second"
            for state in (a, b):
                with mock.patch.object(runner, "DEV", state):
                    command = next(cmd for name, _, cmd, _ in runner.steps("linux", ["browser"], False, None)
                                   if name == "engines")
                    # Stand in for the installer, writing through the same paths.
                    command[command.index("browser-engines.sh")] = str(home / "install.sh")
                    (home / "install.sh").write_text(
                        'mkdir -p "$2/plugins/cft" "$2/plugins/camoufox" "$2/profiles"\n'
                        'touch "$2/plugins/cft/chrome" "$2/plugins/camoufox/node"\n')
                    subprocess.run(command, cwd=runner.LATCH, env=dict(os.environ, HOME=tmp), check=True)
            a, b = (state / runner.engines_state("linux").name for state in (a, b))
            for file in ("plugins/cft/chrome", "plugins/camoufox/node"):
                self.assertTrue((a / file).samefile(b / file))
            self.assertFalse((a / "profiles").samefile(b / "profiles"))

    def test_local_runtime_edits_cannot_supply_a_clean_checkouts_camoufox(self):
        with tempfile.TemporaryDirectory(dir=runner.DEV / "tests") as tmp:
            root = Path(tmp)
            (root / "camoufox/sqlite").mkdir(parents=True)
            for file in ("package.json", "package-lock.json", "sqlite/index.js"):
                (root / "camoufox" / file).touch()
            (root / "src/browser").mkdir(parents=True)
            for engine in runner.ENGINES:
                pin = Path("src/browser", engine + ".json")
                (root / pin).touch()
            command = ["python3", runner.ROOT / "scripts/test_engines.py", "true", "--state-dir", root]
            subprocess.run(command, cwd=root, env=dict(os.environ, HOME=tmp), check=True)
            chrome, fox = (root / "plugins" / engine for engine in runner.ENGINES)
            before = chrome.resolve(), fox.resolve()
            (root / "camoufox/sqlite/index.js").write_text("changed")
            subprocess.run(command, cwd=root, env=dict(os.environ, HOME=tmp), check=True)
            self.assertEqual(chrome.resolve(), before[0])
            self.assertNotEqual(fox.resolve(), before[1])

    def test_gatekeeper_rejects_either_saved_remote_before_running_cargo(self):
        with tempfile.TemporaryDirectory() as folder:
            state = Path(folder)
            for name, text in (("config.json", '{"api_url":"https://api.plow.co"}'),
                               ("plow-url", "http://localhost.example.org")):
                path = state / name
                path.write_text(text)
                result = subprocess.run([runner.ROOT / "scripts/test_env.py", "cargo", "--version"],
                                        env=dict(os.environ, LATCH_GATEKEEPER_STATE=folder),
                                        capture_output=True, text=True)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("loopback", result.stderr)
                path.unlink()

    def test_no_inherited_login(self):
        names = ("PLOW_AGENT_TOKEN", "PLOW_API_BASE", "PLOW_API_URL", "PLOW_HOME",
                 "LATCH_STATE_DIR", "LATCH_BUILD_API_URL", "LATCH_BUILD_STATE_DIR")
        with mock.patch.dict(os.environ, dict.fromkeys((*names, "PLOW_TOKEN_FILE"), "live")):
            env = runner.cargo_env("linux")
        self.assertFalse(set(names).intersection(env))
        self.assertEqual(env["PLOW_TOKEN_FILE"], "/dev/null/none")

    def test_no_suite_is_this_oss_gate(self):
        self.assertEqual(plan()[1], runner.GATE["macos"])
        self.assertEqual(plan(where="container")[1], runner.GATE["container"])

    def test_the_container_says_why_it_has_no_lifecycle(self):
        _, suites, _, not_here = plan(where="container")
        self.assertNotIn("lifecycle", suites)
        self.assertIn(("lifecycle", "not available in the container (runs in CI and on the Pi)"), not_here)
        with self.assertRaises(SystemExit) as refused:
            plan("lifecycle", where="container")
        self.assertIn("not available in the container", str(refused.exception))

    def test_a_suite_that_cannot_run_here_is_refused_not_skipped(self):
        for argv, where, says in ((["messages"], "container", "macOS only"),
                                  (["nonsense"], "macos", "no suite nonsense")):
            with self.assertRaises(SystemExit) as refused:
                plan(*argv, where=where)
            self.assertIn(says, str(refused.exception))

    def test_a_gate_without_pinned_engines_leaves_them_out_and_says_why(self):
        unpinned = {"cft": False, "camoufox": True}
        with mock.patch.object(runner, "pinned_engines", return_value=unpinned), \
                mock.patch.object(runner, "pin_platform", return_value="linux_x64"), \
                mock.patch.object(runner.shutil, "which", return_value="/usr/bin/tool"), \
                mock.patch.object(runner.subprocess, "run", return_value=mock.Mock(returncode=0)):
            _, suites, gate, not_here = plan(where="linux")
            self.assertTrue(gate)
            self.assertEqual(suites, ["core", "sandbox", "lifecycle", "installer"])
            skipped = dict(not_here)
            for suite in ("browser", "scenario"):
                self.assertIn("no Chrome for Testing is pinned for linux_x64", skipped[suite])
            for argv in (["browser"], ["gate", "scenario"]):
                with self.assertRaises(SystemExit) as refused:
                    plan(*argv, where="linux")
                self.assertIn("no Chrome for Testing is pinned for linux_x64", str(refused.exception))

    def test_a_laptops_gate_without_systemd_leaves_lifecycle_out_but_ci_and_naming_it_fail(self):
        with mock.patch.object(runner.shutil, "which", return_value="/usr/bin/tool"), \
                mock.patch.object(runner, "pinned_engines", return_value={"cft": True, "camoufox": True}), \
                mock.patch.object(runner.subprocess, "run", return_value=mock.Mock(returncode=1)):
            _, suites, _, not_here = plan(where="linux")
            self.assertNotIn("lifecycle", suites)
            self.assertIn("systemd user session", dict(not_here)["lifecycle"])
            for argv, ci in ((["lifecycle"], False), ([], True)):
                args = runner.argparse.Namespace(suites=argv, linux=False, shard=None, ci=ci, dry_run=True,
                                                 build_archive=None, from_archive=None, only=None)
                with mock.patch.object(runner, "where_we_are", return_value="linux"), \
                        self.assertRaises(SystemExit) as refused:
                    runner.plan(args)
                self.assertIn("systemd user session", str(refused.exception))

    def test_a_locked_or_sleeping_mac_refuses_the_app_tests_and_runs_the_rest(self):
        with mock.patch.object(runner, "screen_unusable", return_value="display is off"):
            for argv in ([], ["installer"]):
                with self.assertRaises(SystemExit) as refused:
                    plan(*argv)
                self.assertIn("installer: ", str(refused.exception))
                self.assertIn("this Mac's display is off: wake and unlock it", str(refused.exception))
            self.assertEqual(plan("core", "browser")[1], ["core", "browser"])
            # The second shard runs no installer step, so it still runs.
            args = runner.argparse.Namespace(suites=[], linux=False, shard="2/2", ci=True, dry_run=True,
                                             build_archive=None, from_archive=None, only=None)
            with mock.patch.object(runner, "where_we_are", return_value="macos"), \
                    mock.patch.object(runner.shutil, "which", return_value="/usr/bin/tool"):
                self.assertIn("installer", runner.plan(args)[1])
            self.assertIn("installer", plan("installer", where="linux")[1])

    def test_a_missing_tool_exits_127_with_how_to_install_it(self):
        for missing, argv, where in (("cargo", [], "macos"), ("cargo-nextest", ["core"], "macos"),
                                     ("docker", [], "container")):
            def which(tool):
                return None if tool == missing else f"/usr/bin/{tool}"
            # As the launcher: not inside the container, as `just test --linux`
            # itself runs there.
            launcher = {k: v for k, v in runner.os.environ.items() if k != "LATCH_TEST_CONTAINER"}
            with mock.patch.object(runner.shutil, "which", side_effect=which), \
                    mock.patch.dict(runner.os.environ, launcher, clear=True), \
                    mock.patch("sys.stderr", new_callable=io.StringIO) as said, \
                    self.assertRaises(SystemExit) as stopped:
                plan(*argv, where=where)
            self.assertEqual(stopped.exception.code, 127, missing)
            self.assertIn(f"{missing} is not installed; {runner.INSTALL[missing]}", said.getvalue())

    def test_inside_the_container_cargo_is_needed_and_docker_is_not(self):
        def which(tool):
            return None if tool == "docker" else f"/usr/bin/{tool}"
        with mock.patch.dict(runner.os.environ, {"LATCH_TEST_CONTAINER": "1"}), \
                mock.patch.object(runner.shutil, "which", side_effect=which):
            self.assertEqual(plan(where="container")[1], runner.GATE["container"])
        with mock.patch.dict(runner.os.environ, {"LATCH_TEST_CONTAINER": "1"}), \
                mock.patch.object(runner.shutil, "which", return_value=None), \
                mock.patch("sys.stderr", new_callable=io.StringIO) as said, \
                self.assertRaises(SystemExit) as stopped:
            plan(where="container")
        self.assertEqual(stopped.exception.code, 127)
        self.assertIn("cargo is not installed", said.getvalue())

    def test_the_shared_build_lints_and_archives_once_and_shards_test_it(self):
        with tempfile.TemporaryDirectory() as directory:
            archive = Path(directory) / "tests.tar.zst"
            build = [name for name, *_ in runner.steps("linux", runner.GATE["linux"], True, None,
                                                       ("out", archive))]
            self.assertEqual(build, ["fmt", "clippy", "build"])
            shard = runner.steps("linux", runner.GATE["linux"], True, (1, 4), ("in", archive))
            names = [name for name, *_ in shard]
            self.assertNotIn("build", names)
            self.assertNotIn("clippy", names)
            rust = next(command for name, _, command, _ in shard if name == "rust")
            self.assertIn("--archive-file", rust)
            self.assertEqual(rust[rust.index("--extract-to") + 1], str(runner.LATCH))
            self.assertIn("hash:1/4", rust)
            self.assertNotIn("--profile", rust)
            ci = runner.steps("linux", ["core"], False, None, None, ci=True)
            ci_rust = next(command for name, _, command, _ in ci if name == "rust")
            self.assertEqual(ci_rust[ci_rust.index("--profile") + 1], "ci")
            mac = runner.steps("macos", ["core"], False, None, None, ci=True)
            mac_rust = next(command for name, _, command, _ in mac if name == "rust")
            self.assertEqual(mac_rust[mac_rust.index("--profile") + 1], "ci-mac")
            self.assertNotIn("--features", rust)
            # The build job has no bubblewrap or systemd session, and needs neither.
            def which(tool):
                return None if tool == "bwrap" else f"/usr/bin/{tool}"
            with mock.patch.object(runner.shutil, "which", side_effect=which), \
                    mock.patch.object(runner.subprocess, "run", return_value=mock.Mock(returncode=1)), \
                    mock.patch.object(runner, "where_we_are", return_value="linux"):
                args = runner.argparse.Namespace(suites=[], linux=False, shard=None, ci=True, dry_run=True,
                                                 build_archive=str(archive), from_archive=None, only=None)
                self.assertIn("lifecycle", runner.plan(args)[1])
            with mock.patch.object(runner.shutil, "which", return_value="/usr/bin/tool"), \
                    mock.patch.object(runner.subprocess, "run", return_value=mock.Mock(returncode=0)):
                args = runner.argparse.Namespace(suites=[], linux=False, shard="1/4", ci=True, dry_run=True,
                                                 build_archive=None, from_archive=str(archive), only=None)
                with mock.patch.object(runner, "where_we_are", return_value="linux"), \
                        self.assertRaises(SystemExit) as refused:
                    runner.plan(args)
                self.assertIn("no archive at", str(refused.exception))

    def test_only_skips_lint_and_the_non_rust_checks_and_takes_part_of_a_name(self):
        names = [name for name, *_ in runner.steps("macos", runner.GATE["macos"], True, None, only="x")]
        self.assertEqual([n for n in names if n not in ("build", "engines", "rust")], [])
        for bad in ("a b", "x)|all()", ""):
            with self.assertRaises(SystemExit):
                args = runner.argparse.Namespace(suites=[], linux=False, shard=None, ci=False, dry_run=True,
                                                 build_archive=None, from_archive=None, only=bad)
                with mock.patch.object(runner, "where_we_are", return_value="macos"), \
                        mock.patch.object(runner.shutil, "which", return_value="/usr/bin/tool"):
                    runner.plan(args)

    def test_only_reaches_the_run_inside_the_container_and_needs_a_rust_suite(self):
        args = runner.argparse.Namespace(suites=["browser"], linux=True, shard=None, ci=False,
                                         dry_run=False, build_archive=None, from_archive=None,
                                         only="a_check")
        with mock.patch.object(runner.subprocess, "run", return_value=mock.Mock(returncode=0)) as ran:
            runner.in_container(args)
        inner = ran.call_args_list[-1].args[0]
        self.assertIn(f"{runner.cache() / 'docker'}:/tmp/.latch-test-engines", inner)
        self.assertNotIn(f"{runner.cache()}:/tmp/.latch-test-engines", inner)
        self.assertIn(f"--security-opt=seccomp={runner.LATCH / 'docker/seccomp.json'}", inner)
        self.assertEqual(inner[inner.index("scripts/test.py"):], ["scripts/test.py", "browser", "--only", "a_check"])
        with self.assertRaises(SystemExit) as refused:
            args = runner.argparse.Namespace(suites=["installer"], linux=False, shard=None, ci=False,
                                             dry_run=True, build_archive=None, from_archive=None,
                                             only="a_check")
            with mock.patch.object(runner, "where_we_are", return_value="macos"), \
                    mock.patch.object(runner.shutil, "which", return_value="/usr/bin/tool"):
                runner.plan(args)
        self.assertIn("installer has none", str(refused.exception))

    def test_the_container_takes_six_cpus_and_8g_unless_told_otherwise(self):
        args = runner.argparse.Namespace(suites=["core"], linux=True, shard=None, ci=False,
                                         dry_run=False, build_archive=None, from_archive=None, only=None)

        def docker_run(env):
            with mock.patch.dict(runner.os.environ, env), \
                    mock.patch.object(runner.subprocess, "run", return_value=mock.Mock(returncode=0)) as ran:
                runner.in_container(args)
            return ran.call_args_list[-1].args[0]

        def flag(command, name):
            return command[command.index(name) + 1]

        with mock.patch.dict(runner.os.environ):
            runner.os.environ.pop("LATCH_LINUX_CPUS", None)
            runner.os.environ.pop("LATCH_LINUX_MEMORY", None)
            default = docker_run({})
        self.assertEqual((flag(default, "--cpus"), flag(default, "--memory")), ("6", "8g"))
        self.assertIn("NEXTEST_TEST_THREADS=6", default)
        told = docker_run({"LATCH_LINUX_CPUS": "2.5", "LATCH_LINUX_MEMORY": "4g"})
        self.assertEqual((flag(told, "--cpus"), flag(told, "--memory")), ("2.5", "4g"))
        self.assertIn("NEXTEST_TEST_THREADS=2", told)
        self.assertLess(told.index("--cpus"), told.index(runner.IMAGE))
        with self.assertRaises(SystemExit):
            docker_run({"LATCH_LINUX_CPUS": "all"})

    def test_the_container_is_linux_arm64_on_any_host(self):
        for machine in ("x86_64", "arm64"):
            with mock.patch.object(runner.platform, "machine", return_value=machine):
                self.assertEqual(runner.pin_platform("container"), "linux_arm64")

    def test_a_named_suite_is_added_to_the_gate_once(self):
        self.assertEqual(plan("gate", "core")[1], runner.GATE["macos"])
        self.assertEqual(plan("scenario", "gate")[1], runner.GATE["macos"] + ["scenario"])


if __name__ == "__main__":
    unittest.main()
