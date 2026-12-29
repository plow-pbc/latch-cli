"""Run the packaged installer with local, hash-verified plugin fixtures."""
import fcntl
import hashlib
import json
import os
from pathlib import Path
import plistlib
import re
import shlex
import shutil
import signal
import subprocess
import sys
import tempfile
import tarfile
import termios
import threading
import unittest
import zipfile


ROOT = Path(__file__).resolve().parents[1]
# The calling session's own latch and plow settings (its state folder, plow
# home, an agent's credential) would send an install to real state: no
# install here sees them.
for name in [name for name in os.environ if name.startswith(("LATCH_", "PLOW_"))]:
    del os.environ[name]
# No install here reaches the real /Applications: it stands in for it with a
# folder that doesn't exist, so a Mac app goes to the fake HOME's
# ~/Applications, unless a test names a folder of its own.
os.environ["LATCH_APPLICATIONS"] = "/nonexistent/Applications"


def seed_gog(setup, state):
    """gog already in `state`, as `setup`'s pin names it: nothing to download."""
    gog = state / "plugins/gog/1.0/gog"
    gog.parent.mkdir(parents=True, exist_ok=True)
    gog.write_bytes(b"local-gog-fixture")
    pin = setup / "src/google/pin.json"
    pin.parent.mkdir(parents=True, exist_ok=True)
    pin.write_text(json.dumps({
        "version": "1.0", "sha256": hashlib.sha256(gog.read_bytes()).hexdigest()}, indent=2))


def seed_camoufox(setup, state):
    """Camoufox already in `state`, as `setup`'s pin names it: nothing to
    download."""
    pin = setup / "src/browser/camoufox.json"
    pin.parent.mkdir(parents=True, exist_ok=True)
    # The pin's fixed shape, as browser-engines.sh reads it with sed.
    pin.write_text('{\n  "version": "1.0-beta.1"\n}\n')
    (setup / "camoufox").mkdir(exist_ok=True)
    (setup / "camoufox/package-lock.json").write_text("{}\n")
    installed = state / "plugins/camoufox/1.0-beta.1"
    installed.mkdir(parents=True)
    shutil.copyfile(pin, installed / "manifest.json")


def fixture(root, state, binary_script, system="FixtureOS", machine="x86_64", macos="26.0"):
    """install-binary.sh, with the scripts it runs, beside a fake latch, with
    a local gog pinned in `state`, a `uname` that names `system` and
    `machine`, and a `sw_vers` that names `macos`. Returns the setup folder,
    the binary and the folder to put first on PATH."""
    setup = root / "setup"
    setup.mkdir()
    for name in ["install-binary.sh", "install-packages.sh", "browser-engines.sh"]:
        shutil.copyfile(ROOT / "latch" / name, setup / name)
    binary = setup / "latch"
    binary.write_text(binary_script)
    binary.chmod(0o755)
    seed_gog(setup, state)
    tools = root / "tools"
    tools.mkdir()
    uname = tools / "uname"
    uname.write_text(f'#!/bin/sh\ncase "$1" in -s) echo {system};; -m) echo {machine};; esac\n')
    uname.chmod(0o755)
    sw_vers = tools / "sw_vers"
    sw_vers.write_text(f'#!/bin/sh\necho {macos}\n')
    sw_vers.chmod(0o755)
    fake_codesign(tools)
    return setup, binary, tools


def fake_codesign(tools):
    """codesign as the installer asks it: an app's team is the one its
    Contents/signer names (none: not set), and a requirement holds for an
    app whose Info.plist has its identifier (if it names one: no bundle id
    is read without plutil) and whose team is any it names."""
    (tools / "codesign").write_text(f"#!{sys.executable}\n" + r'''import pathlib, re, sys
app = pathlib.Path(sys.argv[-1])
signer = app / "Contents/signer"
team = signer.read_text() if signer.is_file() else "not set"
if sys.argv[1] == "-dv":
    sys.exit(print(f"TeamIdentifier={team}", file=sys.stderr))
plist = app / "Contents/Info.plist"
ident = re.search(r'identifier "([^"]*)"', sys.argv[2]).group(1)
teams = re.findall(r'subject\.OU\] = "([^"]*)"', sys.argv[2])
named = not ident or plist.is_file() and f">{ident}<" in plist.read_text()
sys.exit(0 if named and team in (teams or [team]) else 1)
''')
    (tools / "codesign").chmod(0o755)


def drain(terminal):
    """Reads a terminal's main side until its other side is closed."""
    try:
        while os.read(terminal, 4096):
            pass
    except OSError:
        pass


def at_terminal(args, cwd, env):
    """Runs `args` at a terminal of its own, as a person's: what /dev/tty opens."""
    main, side = os.openpty()
    # Read what it shows, so it never waits on a full terminal.
    shown = threading.Thread(target=drain, args=(main,))
    shown.start()
    result = subprocess.run(
        args, cwd=cwd, env=env, stdin=subprocess.DEVNULL, stdout=side,
        stderr=side, start_new_session=True, timeout=60,
        preexec_fn=lambda: fcntl.ioctl(1, termios.TIOCSCTTY, 0))
    os.close(side)
    shown.join()
    os.close(main)
    return result


class BinaryInstall(unittest.TestCase):
    def install(self, custom=False, source="last", no_args=False):
        parent = ROOT / ".dev/tests"
        parent.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=parent) as directory:
            root = Path(directory)
            home = root / "home"
            # A fresh host keeps its state in ~/.plow/host.
            state = home / ".plow/host" if no_args else root / "state"
            # On this fixture OS Camoufox has no build: says so.
            setup, binary, tools = fixture(root, state, "#!/bin/sh\n"
                '[ "${1-}" = state-dir ] && echo "$HOME/.plow/host" || echo installed-fixture\n')
            options = [] if no_args else ["--state-dir", str(state)]
            destination = home / ".local/bin/latch"
            if custom:
                options += ["--bin-dir", "team tools/bin"]
                destination = root / "team tools/bin/latch"
            if no_args or source == "implicit":
                arguments = options
            elif source == "first":
                arguments = [str(binary), *options]
            elif source == "middle":
                arguments = [*options[:2], str(binary), *options[2:]]
            else:
                arguments = [*options, str(binary)]
            args = ["sh", str(setup / "install-binary.sh"), *arguments]
            env = {**os.environ, "HOME": str(home), "PATH": f"{tools}:{os.environ['PATH']}"}
            result = subprocess.run(args, cwd=root, env=env, capture_output=True, text=True)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(destination.read_bytes(), binary.read_bytes())
            self.assertEqual(subprocess.check_output([str(destination)], text=True), "installed-fixture\n")
            if custom:
                self.assertFalse((home / ".local/bin/latch").exists())
            self.assertFalse((home / ".latch").exists())
            again = subprocess.run(args, cwd=root, env=env, capture_output=True, text=True)
            self.assertEqual(again.returncode, 0, again.stderr)
            self.assertIn("latch already installed", again.stdout)

    def test_default_bin_directory(self):
        self.install()

    def test_relative_bin_directory_with_spaces(self):
        self.install(custom=True)

    def test_no_arguments_installs_the_adjacent_binary(self):
        self.install(no_args=True)

    def test_options_without_a_binary_path(self):
        self.install(custom=True, source="implicit")

    def test_options_after_the_binary(self):
        self.install(custom=True, source="first")

    def test_options_on_both_sides_of_the_binary(self):
        self.install(custom=True, source="middle")

    def test_latch_state_dir_names_the_state_folder_without_the_option(self):
        parent = ROOT / ".dev/tests"
        parent.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=parent) as directory:
            root = Path(directory)
            state = root / "state"
            setup, binary, tools = fixture(root, state, "#!/bin/sh\n")
            env = {**os.environ, "HOME": str(root / "home"), "LATCH_STATE_DIR": str(state),
                   "PATH": f"{tools}:{os.environ['PATH']}"}
            result = subprocess.run(["sh", str(setup / "install-binary.sh"), "--no-browser", str(binary)],
                                    cwd=root, env=env, capture_output=True, text=True,
                                    stdin=subprocess.DEVNULL)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertIn(f"gog 1.0 already installed at {state}/plugins/gog/1.0/gog", result.stdout)

    def test_setup_runs_only_at_a_terminal_and_not_when_told_not_to(self):
        parent = ROOT / ".dev/tests"
        parent.mkdir(parents=True, exist_ok=True)
        # An upgrade (a login there already) never runs it, even at a terminal.
        for terminal, extra, upgrade, runs in [
                (False, [], False, False), (True, [], False, True),
                (True, ["--non-interactive"], False, False), (True, [], True, False)]:
            with tempfile.TemporaryDirectory(dir=parent) as directory:
                root = Path(directory)
                state = root / "state"
                called = root / "called"
                setup, binary, tools = fixture(root, state,
                                               f'#!/bin/sh\necho "$@" >> "{called}"\n')
                if upgrade:
                    (state / "config.json").write_text("{}")
                env = {**os.environ, "HOME": str(root / "home"),
                       "PATH": f"{tools}:{os.environ['PATH']}"}
                args = ["sh", str(setup / "install-binary.sh"), "--state-dir", str(state),
                        "--no-browser", *extra, str(binary)]
                if terminal:
                    result = at_terminal(args, root, env)
                else:
                    result = subprocess.run(args, cwd=root, env=env, capture_output=True,
                                            stdin=subprocess.DEVNULL)
                self.assertEqual(result.returncode, 0)
                ran = called.read_text() if called.exists() else ""
                # Every install removes the helper versions the new latch does not run.
                pruned = f"--state-dir {state} prune-helpers\n"
                self.assertEqual(ran, pruned + (f"--state-dir {state} setup\n" if runs else ""),
                                 (terminal, extra, upgrade))

    def test_a_first_mac_install_at_a_terminal_opens_the_app_from_macos_26(self):
        parent = ROOT / ".dev/tests"
        parent.mkdir(parents=True, exist_ok=True)
        # What a first install ends with: the app opened (its arguments), or
        # `latch setup` run (latch's), or neither. An explicit --state-dir
        # or LATCH_STATE_DIR, here a relative one, reaches the app as an
        # absolute path.
        for macos, given, extra, upgrade, opens, runs in [
                ("26.0", True, [], False, "--args --state-dir {state}", ""),
                ("26.0", "env", [], False, "--args --state-dir {state}", ""),
                ("27.1", False, [], False, "", ""),
                ("26.0", True, ["--non-interactive"], False, None, ""),
                ("26.0", True, [], True, None, ""),
                ("15.7.1", True, [], False, None, "--state-dir state setup\n")]:
            case = (macos, given, extra, upgrade)
            with tempfile.TemporaryDirectory(dir=parent) as directory:
                root = Path(directory)
                home = root / "home"
                state = root / "state"
                called, opened = root / "called", root / "opened"
                setup, _, tools = fixture(root, state, "", system="Darwin", machine="arm64",
                                          macos=macos)
                (setup / "latch").unlink()
                inner = setup / "Plow.app/Contents/MacOS/latch"
                inner.parent.mkdir(parents=True)
                inner.write_text(f'#!/bin/sh\n[ "$1" = state-dir ] && echo "{state}" && exit\n'
                                 f'echo "$@" >> "{called}"\n')
                inner.chmod(0o755)
                (setup / "latch").symlink_to("Plow.app/Contents/MacOS/latch")
                tool(tools, "open", f'echo "$@" >> "{opened}"\n')
                if upgrade:
                    (state / "config.json").write_text("{}")
                env = {**os.environ, "HOME": str(home), "PATH": f"{tools}:{os.environ['PATH']}"}
                if given == "env":
                    env["LATCH_STATE_DIR"] = "state"
                options = ["--state-dir", "state"] if given is True else []
                result = at_terminal(["sh", str(setup / "install-binary.sh"), *options,
                                      "--no-browser", *extra, str(setup / "latch")], root, env)
                self.assertEqual(result.returncode, 0, case)
                app = home / "Applications/Plow.app"
                expected = None if opens is None else f"{app} {opens.format(state=state)}".strip() + "\n"
                self.assertEqual(opened.read_text() if opened.exists() else None, expected, case)
                pruned = f"--state-dir {'state' if given else state} prune-helpers\n"
                self.assertEqual(called.read_text() if called.exists() else "", pruned + runs, case)

    def test_a_mac_before_13_is_refused_and_nothing_installed(self):
        parent = ROOT / ".dev/tests"
        parent.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=parent) as directory:
            root = Path(directory)
            home = root / "home"
            state = root / "state"
            setup, binary, tools = fixture(root, state, "", system="Darwin", machine="x86_64",
                                           macos="12.7.6")
            env = {**os.environ, "HOME": str(home), "PATH": f"{tools}:{os.environ['PATH']}"}
            result = subprocess.run(["sh", str(setup / "install-binary.sh"), "--state-dir", str(state),
                                     "--no-browser", str(binary)],
                                    cwd=root, env=env, capture_output=True, text=True)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("latch needs macOS 13 or later, and this Mac runs macOS 12.7.6", result.stderr)
            self.assertFalse(home.exists())

    def test_an_older_mac_is_told_what_it_cannot_run_before_setup(self):
        parent = ROOT / ".dev/tests"
        parent.mkdir(parents=True, exist_ok=True)
        gog = "macOS {}: Google accounts (gog) need macOS 15 or later and won't work on this Mac"
        window = "macOS {}: the app's window needs macOS 26 or later; set up in Terminal with `latch setup`"
        for macos, said in [("14.6", [gog, window]), ("15.7.1", [window]), ("26.0", [])]:
            with tempfile.TemporaryDirectory(dir=parent) as directory:
                root = Path(directory)
                state = root / "state"
                setup, binary, tools = fixture(root, state, "", system="Darwin", machine="arm64",
                                               macos=macos)
                env = {**os.environ, "HOME": str(root / "home"),
                       "PATH": f"{tools}:{os.environ['PATH']}"}
                result = subprocess.run(["sh", str(setup / "install-binary.sh"), "--state-dir",
                                         str(state), "--no-browser", "--non-interactive",
                                         str(binary)],
                                        cwd=root, env=env, capture_output=True, text=True)
                self.assertEqual(result.returncode, 0, result.stderr)
                lines = result.stdout.splitlines()
                for line in (gog, window):
                    shown = f"install-binary.sh: {line.format(macos)}"
                    self.assertEqual(shown in lines, line in said, (macos, result.stdout))
                if said:
                    # Before what setup says next.
                    self.assertLess(lines.index(f"install-binary.sh: {said[-1].format(macos)}"),
                                    lines.index("install-binary.sh: next: run `latch setup` to log in and set up the rest"))

    def test_a_login_an_older_install_left_and_latch_moved_aside_is_still_a_first_install(self):
        parent = ROOT / ".dev/tests"
        parent.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=parent) as directory:
            root = Path(directory)
            state = root / "state"
            called = root / "called"
            # As latch does with an unmarked folder's leftovers: moved aside
            # on its first command, here the prune.
            setup, binary, tools = fixture(root, state, (
                f'#!/bin/sh\necho "$@" >> "{called}"\n'
                f'case "$*" in *prune-helpers*) mkdir -p "{root}/aside" && '
                f'mv "{state}/config.json" "{root}/aside/";; esac\n'))
            (state / "config.json").write_text("{}")
            env = {**os.environ, "HOME": str(root / "home"),
                   "PATH": f"{tools}:{os.environ['PATH']}"}
            result = at_terminal(["sh", str(setup / "install-binary.sh"), "--state-dir", str(state),
                                  "--no-browser", str(binary)], root, env)
            self.assertEqual(result.returncode, 0)
            self.assertEqual(called.read_text(),
                             f"--state-dir {state} prune-helpers\n--state-dir {state} setup\n")

    def test_a_state_folder_latch_refuses_stops_the_install_before_setup(self):
        parent = ROOT / ".dev/tests"
        parent.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=parent) as directory:
            root = Path(directory)
            state = root / "state"
            called = root / "called"
            refusal = ('{"error":{"code":"state_format","exit":1,"message":"state holds what latch '
                       'did not put there (dev.json)","next":"mkdir -m 700 x && mv state/dev.json x/"}}')
            setup, binary, tools = fixture(root, state, (
                f'#!/bin/sh\necho "$@" >> "{called}"\n'
                f'case "$*" in *prune-helpers*) echo \'{refusal}\' >&2; exit 1;; esac\n'))
            env = {**os.environ, "HOME": str(root / "home"),
                   "PATH": f"{tools}:{os.environ['PATH']}"}
            result = at_terminal(["sh", str(setup / "install-binary.sh"), "--state-dir", str(state),
                                  "--no-browser", str(binary)], root, env)
            self.assertNotEqual(result.returncode, 0)
            # Setup never ran.
            self.assertEqual(called.read_text(), f"--state-dir {state} prune-helpers\n")
            result = subprocess.run(["sh", str(setup / "install-binary.sh"), "--state-dir", str(state),
                                     "--no-browser", str(binary)],
                                    cwd=root, env=env, capture_output=True, text=True,
                                    stdin=subprocess.DEVNULL)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn(refusal, result.stderr)
            self.assertIn(f"install-binary.sh: latch can't use {state} as it is: clear it as the line "
                          "above says, then run `latch setup`", result.stderr)
            self.assertNotIn("could not remove older helper versions", result.stderr + result.stdout)

    def test_macos_release_installs_the_app_and_updates_it_in_place(self):
        parent = ROOT / ".dev/tests"
        parent.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=parent) as directory:
            root = Path(directory)
            state = root / "state"
            setup, binary, tools = fixture(root, state, "", system="Darwin", machine="arm64")
            binary.unlink()
            # Camoufox already in place, so nothing is downloaded.
            seed_camoufox(setup, state)
            # A release's layout: the app, and `latch` beside install-binary.sh leading into it.
            app = setup / "Plow.app"
            (app / "Contents/MacOS").mkdir(parents=True)
            (app / "Contents/Info.plist").write_bytes(plistlib.dumps({"CFBundleIdentifier": "co.plow.latch.cli"}))
            (app / "Contents/signer").write_text("3559PD337Z")
            inner = app / "Contents/MacOS/latch"
            binary.symlink_to("Plow.app/Contents/MacOS/latch")
            home = root / "home"
            env = {**os.environ, "HOME": str(home), "PATH": f"{tools}:{os.environ['PATH']}"}
            args = ["sh", str(setup / "install-binary.sh"), "--state-dir", str(state), str(setup / "latch")]
            installed = home / "Applications/Plow.app"
            link = home / ".local/bin/latch"

            for build in ["one", "two"]:
                inner.write_text(f"#!/bin/sh\necho app-{build}\n")
                inner.chmod(0o755)
                result = subprocess.run(args, cwd=root, env=env, capture_output=True, text=True)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertIn("installed Plow.app", result.stdout)
                self.assertTrue(link.is_symlink())
                self.assertEqual(os.readlink(link), str(installed / "Contents/MacOS/latch"))
                self.assertEqual(subprocess.check_output([str(link)], text=True), f"app-{build}\n")
                self.assertEqual((installed / "Contents/Info.plist").read_bytes(),
                                 (app / "Contents/Info.plist").read_bytes())
            self.assertFalse((home / "Applications/Plow.app.new").exists())
            # The same build again, as the app's own `latch update TAG`
            # installs it to finish an install dragged from the disk image:
            # its window, which asked for it, is never quit.
            asked = root / "lsappinfo-asked"
            tool(tools, "lsappinfo", f'echo "$*" >> "{asked}"\n')
            again = subprocess.run(args, cwd=root, env=env, capture_output=True, text=True)
            self.assertEqual(again.returncode, 0, again.stderr)
            self.assertIn("Plow.app already installed", again.stdout)
            self.assertIn("latch already linked", again.stdout)
            self.assertFalse(asked.exists())
            (tools / "lsappinfo").unlink()

            # A new window with the same latch is a new app, and installs.
            (app / "Contents/Frameworks").mkdir()
            (app / "Contents/Frameworks/libPlowLatchUI.dylib").write_text("window-two\n")
            window = subprocess.run(args, cwd=root, env=env, capture_output=True, text=True)
            self.assertEqual(window.returncode, 0, window.stderr)
            self.assertIn("installed Plow.app", window.stdout)
            self.assertEqual((installed / "Contents/Frameworks/libPlowLatchUI.dylib").read_text(),
                             "window-two\n")

            # An update whose final rename fails keeps the working app and link.
            failing_mv = tools / "mv"
            failing_mv.write_text('#!/bin/sh\ncase "$1" in *.app.new) exit 73;; esac\nexec /bin/mv "$@"\n')
            failing_mv.chmod(0o755)
            inner.write_text("#!/bin/sh\necho app-three\n")
            failed = subprocess.run(args, cwd=root, env=env, capture_output=True, text=True)
            self.assertNotEqual(failed.returncode, 0, failed.stdout)
            self.assertIn("still at", failed.stderr)
            self.assertEqual(subprocess.check_output([str(link)], text=True), "app-two\n")
            leftovers = sorted(path.name for path in (home / "Applications").iterdir())
            self.assertEqual(leftovers, ["Plow.app"])

            # A run cut short with the old app moved aside: the next run puts
            # the new one in place and leaves nothing behind.
            failing_mv.unlink()
            installed.rename(home / "Applications/Plow.app.old")
            resumed = subprocess.run(args, cwd=root, env=env, capture_output=True, text=True)
            self.assertEqual(resumed.returncode, 0, resumed.stderr)
            self.assertEqual(subprocess.check_output([str(link)], text=True), "app-three\n")
            leftovers = sorted(path.name for path in (home / "Applications").iterdir())
            self.assertEqual(leftovers, ["Plow.app"])

            # What isn't latch's app is never restored, replaced or removed:
            # a folder where a run cut short leaves one, or an app claiming
            # latch's id that the release's team did not sign.
            shutil.rmtree(installed)
            for unrelated in ["Plow.app.old", "Plow.app.new", "Plow.app"]:
                candidate = installed.parent / unrelated
                shutil.copytree(app, candidate)
                (candidate / "Contents/signer").write_text("OTHERTEAM1")
                refused = subprocess.run(args, cwd=root, env=env, capture_output=True, text=True)
                self.assertNotEqual(refused.returncode, 0, refused.stdout)
                self.assertEqual(list(installed.parent.iterdir()), [candidate])
                self.assertEqual((candidate / "Contents/signer").read_text(), "OTHERTEAM1")
                shutil.rmtree(candidate)
            # Nor a link to an app not there yet: it stays once the shared
            # folder's app it names is installed.
            shared = root / "Applications"
            shared.mkdir()
            installed.symlink_to(shared / "Plow.app")
            moved = subprocess.run(args, cwd=root, env={**env, "LATCH_APPLICATIONS": str(shared)},
                                   capture_output=True, text=True)
            self.assertEqual(moved.returncode, 0, moved.stderr)
            self.assertEqual(os.readlink(installed), str(shared / "Plow.app"))

    def test_client_only_installs_latch_alone_and_asks_nothing(self):
        parent = ROOT / ".dev/tests"
        parent.mkdir(parents=True, exist_ok=True)
        # A fresh Linux machine and a fresh macOS 26 one, each at a terminal:
        # no gog pin, Messages reader, bubblewrap or engine script is there to
        # find, root is never asked for, no setup runs and no app opens.
        for system in ["Linux", "Darwin"]:
            with tempfile.TemporaryDirectory(dir=parent) as directory:
                root = Path(directory)
                home = root / "home"
                state = home / ".latch"
                called, asked = root / "called", root / "asked"
                setup = root / "setup"
                setup.mkdir()
                shutil.copyfile(ROOT / "latch/install-binary.sh", setup / "install-binary.sh")
                tools = root / "tools"
                tools.mkdir()
                link_basic_tools(tools)
                for name in ["readlink", "basename", "ln", "diff"]:
                    (tools / name).symlink_to(shutil.which(name))
                tool(tools, "uname", f'case "$1" in -s) echo {system};; -m) echo arm64;; esac\n')
                tool(tools, "sw_vers", "echo 26.0\n")
                for name in ["sudo", "apt-get", "open", "curl"]:
                    tool(tools, name, f'echo "{name} $*" >> "{asked}"\n')
                latch = f'#!/bin/sh\necho "$@" >> "{called}"\n'
                if system == "Darwin":
                    inner = setup / "Plow.app/Contents/MacOS/latch"
                    inner.parent.mkdir(parents=True)
                    inner.write_text(latch)
                    inner.chmod(0o755)
                    (setup / "latch").symlink_to("Plow.app/Contents/MacOS/latch")
                    (setup / "Plow.app/Contents/MacOS/latch-messages").write_text("reader")
                    fake_codesign(tools)
                    installed = home / "Applications/Plow.app/Contents/MacOS/latch"
                else:
                    tool(setup, "latch", latch.removeprefix("#!/bin/sh\n"))
                    installed = home / ".local/bin/latch"
                env = {**os.environ, "HOME": str(home), "PATH": str(tools)}
                result = at_terminal(["sh", str(setup / "install-binary.sh"), "--client-only"],
                                     root, env)
                self.assertEqual(result.returncode, 0, system)
                self.assertEqual(installed.read_text(), latch, system)
                self.assertTrue((home / ".local/bin/latch").exists(), system)
                # Only the record that `latch update` installs latch alone again.
                self.assertEqual(sorted(p.relative_to(state).as_posix() for p in state.rglob("*")),
                                 ["plugins", "plugins/client-only"], system)
                self.assertEqual(state.stat().st_mode & 0o777, 0o700, system)
                self.assertFalse(asked.exists(), asked.read_text() if asked.exists() else system)
                self.assertFalse(called.exists(), system)

                # What it says last is to log in, with nothing else to set up.
                said = subprocess.run(["sh", str(setup / "install-binary.sh"), "--client-only",
                                       "--state-dir", str(root / "other")],
                                      cwd=root, env=env, capture_output=True, text=True)
                self.assertEqual(said.returncode, 0, said.stderr)
                self.assertIn("next: run `latch login` to log in", said.stdout)
                self.assertNotIn("setup", said.stdout)

    def test_client_only_logs_in_once_at_a_terminal_with_an_agent_credential(self):
        # A person installing on an agent's computer, which holds the agent's
        # Plow credential: the install logs in. An image's boot (no terminal,
        # or --non-interactive), --no-login, and a state folder latch says is
        # logged in already each leave the login alone.
        parent = ROOT / ".dev/tests"
        parent.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=parent) as directory:
            root = Path(directory)
            setup = root / "setup"
            setup.mkdir()
            shutil.copyfile(ROOT / "latch/install-binary.sh", setup / "install-binary.sh")
            tools = root / "tools"
            tools.mkdir()
            link_basic_tools(tools)
            for name in ["readlink", "basename", "ln", "diff"]:
                (tools / name).symlink_to(shutil.which(name))
            tool(tools, "uname", 'case "$1" in -s) echo Linux;; -m) echo arm64;; esac\n')
            called = root / "called"
            # Logged in once a login ran here, or when the test says so.
            tool(setup, "latch", f'echo "$*" >> "{called}"\n'
                 'case "$*" in *"status --local"*)\n'
                 '  if [ -n "${FAKE_LOGGED_IN:-}" ]; then echo \'{"login":{"peer":{}},"this_machine":{}}\'\n'
                 '  else echo \'{"login":null,"this_machine":{}}\'; fi;; esac\n')

            def install(name, *options, terminal=True, **extra):
                home = root / name
                env = {**os.environ, "HOME": str(home), "PATH": str(tools),
                       "PLOW_AGENT_TOKEN": "agent-credential", **extra}
                args = ["sh", str(setup / "install-binary.sh"), "--client-only", *options]
                if called.exists():
                    called.unlink()
                if terminal:
                    result = at_terminal(args, root, env)
                else:
                    result = subprocess.run(args, cwd=root, env=env, capture_output=True, text=True)
                self.assertEqual(result.returncode, 0, name)
                runs = called.read_text().splitlines() if called.exists() else []
                return [run for run in runs if run.endswith(" login")], result

            logins, _ = install("person")
            self.assertEqual(logins, [f"--state-dir {root / 'person/.latch'} login"])
            logins, said = install("image", terminal=False)
            self.assertEqual(logins, [])
            self.assertIn("next: run `latch login` to log in", said.stdout)
            logins, said = install("image-at-a-terminal", "--non-interactive")
            self.assertEqual(logins, [])
            logins, _ = install("told-not-to", "--no-login")
            self.assertEqual(logins, [])
            logins, _ = install("logged-in", FAKE_LOGGED_IN="1")
            self.assertEqual(logins, [])
            logins, _ = install("no-credential", PLOW_AGENT_TOKEN=" ")
            self.assertEqual(logins, [])
            logins, _ = install("proxied", PLOW_AGENT_TOKEN="", PLOW_API_BASE="http://proxy")
            self.assertEqual(len(logins), 1)

    def test_an_update_of_a_client_only_install_on_linux_without_root_stays_client_only(self):
        # A Linux agent image: a user who isn't root, with no sudo. `latch
        # update` runs the new build's installer with --client-only, as the
        # first install left on record: nothing needs root, no helper goes in.
        # An install without --client-only then makes it a host.
        parent = ROOT / ".dev/tests"
        parent.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=parent) as directory:
            root = Path(directory)
            state = root / "home/.latch"
            setup, binary, tools = fixture(root, state, "#!/bin/sh\necho installed-fixture\n",
                                           system="Linux")
            shutil.rmtree(state)
            link_basic_tools(tools)
            for name in ["readlink", "basename", "ln", "diff"]:
                (tools / name).symlink_to(shutil.which(name))
            asked = root / "asked"
            tool(tools, "apt-get", f'echo "apt-get $*" >> "{asked}"\n')
            env = {**os.environ, "HOME": str(root / "home"), "PATH": str(tools)}
            install = ["sh", str(setup / "install-binary.sh"), "--state-dir", str(state),
                       "--non-interactive"]
            first = subprocess.run([*install, "--client-only", str(binary)], cwd=root, env=env,
                                   capture_output=True, text=True)
            self.assertEqual(first.returncode, 0, first.stderr)
            (setup / "latch").write_text("#!/bin/sh\necho newer-fixture\n")
            updated = subprocess.run([*install, "--client-only", str(binary)], cwd=root, env=env,
                                     capture_output=True, text=True)
            self.assertEqual(updated.returncode, 0, updated.stderr)
            self.assertEqual((root / "home/.local/bin/latch").read_text(),
                             "#!/bin/sh\necho newer-fixture\n")
            self.assertEqual(sorted(p.relative_to(state).as_posix() for p in state.rglob("*")),
                             ["plugins", "plugins/client-only"])
            self.assertFalse(asked.exists(), asked.read_text() if asked.exists() else "")
            self.assertNotIn("bubblewrap", updated.stdout + updated.stderr)

            seed_gog(setup, state)
            tool(tools, "bwrap", "")
            host = subprocess.run([*install, "--no-browser", str(binary)], cwd=root, env=env,
                                  capture_output=True, text=True)
            self.assertEqual(host.returncode, 0, host.stderr)
            self.assertFalse((state / "plugins/client-only").exists())
            self.assertIn("gog 1.0 already installed", host.stdout)

    def test_a_home_this_user_cannot_write_is_refused_with_the_options_that_fix_it(self):
        # As for a user whose HOME is / in a container: no ~/.local/bin to make.
        parent = ROOT / ".dev/tests"
        parent.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=parent) as directory:
            root = Path(directory)
            setup, binary, tools = fixture(root, root / "state", "#!/bin/sh\n")
            home = root / "home"
            home.mkdir(mode=0o555)
            env = {**os.environ, "HOME": f"{home}/", "PATH": f"{tools}:{os.environ['PATH']}"}
            try:
                result = subprocess.run(["sh", str(setup / "install-binary.sh"), "--client-only",
                                         str(binary)], cwd=root, env=env, capture_output=True,
                                        text=True)
            finally:
                home.chmod(0o755)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn(f"can't write to {home}/.local/bin;", result.stderr)
            self.assertIn("--bin-dir DIR", result.stderr)
            self.assertIn("LATCH_STATE_DIR", result.stderr)
            self.assertNotIn("//", result.stderr)
            self.assertFalse((home / ".local").exists())

    def test_client_only_installs_no_browser_so_one_named_is_refused(self):
        result = subprocess.run(["sh", str(ROOT / "latch/install-binary.sh"), "--client-only",
                                 "--browser", "chrome", "/nonexistent/latch"],
                                capture_output=True, text=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("--client-only installs no browser", result.stderr)

    def test_help_needs_no_binary_or_setup(self):
        result = subprocess.run([str(ROOT / "latch/install-binary.sh"), "--help"],
                                capture_output=True, text=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        for option in ["--bin-dir", "--state-dir", "--browser", "--no-browser", "--client-only"]:
            self.assertIn(option, result.stdout)


def fake_latch(version, log, managed=True, stop_ok=True, start_ok=True, running=True,
               attached=False, other_version=False, stop=None, prune="echo '{\"removed\":[]}'",
               login_item="not_registered", may_update=True, migrate_ok=True):
    """A latch that says `version`, reports a host (managed or not, attached
    or not, another version's or not) on `status --local` and its app's
    login item as `login_item`, and writes each stop, start and login item
    registered again to `log`. `stop`, if given, is its whole stop;
    `prune`, its whole `prune-helpers`; `may_update`, whether `may-update`
    lets it replace the app."""
    blocked = '{"code":"other_version","message":"a host from another latch version"}'
    serve = '{"this_machine":{"hosting":{"running":%s,"ready":%s,"managed":%s,"attached":%s,"blocked":%s}}}' % (
        str(running).lower(), str(running and not other_version).lower(), str(managed).lower(),
        str(attached).lower(), blocked if other_version else "null")
    if stop is None:
        stop = 'echo "%s stop" >> "%s"; ' % (version, log) + (
            """echo '{"stopped":true}'""" if stop_ok else "exit 1")
    start = "echo '{}'" if start_ok else "exit 1"
    allowed = "echo '{}'" if may_update else """echo '{"code":"owner_only"}' >&2; exit 1"""
    return f"""#!/bin/sh
case "$*" in
  --version) echo '{{"version":"{version}"}}' ;;
  *"status --local") echo '{serve}' ;;
  *" stop") {stop} ;;
  *" prune-helpers") {prune} ;;
  *" migrate-safari") echo migrate >> "{log}"; exit {0 if migrate_ok else 1} ;;
  *" may-update") {allowed} ;;
  *"serve -d --again") echo "{version} serve -d --again" >> "{log}"; {start} ;;
  "login-item --again") echo "{version} login-item --again" >> "{log}"; echo '{{"login_item":"enabled"}}' ;;
  "login-item") echo '{{"login_item":"{login_item}"}}' ;;
  *) exit 2 ;;
esac
"""


class HostUpgrade(unittest.TestCase):
    """A managed host running the latch being replaced is stopped first and
    started again with the new one."""

    def upgrade(self, old, new, log, engines_fail=False):
        parent = ROOT / ".dev/tests"
        parent.mkdir(parents=True, exist_ok=True)
        directory = tempfile.TemporaryDirectory(dir=parent)
        self.addCleanup(directory.cleanup)
        root = Path(directory.name)
        state = root / "state"
        setup, binary, tools = fixture(root, state, new)
        if engines_fail:
            tool(setup, "browser-engines.sh", "exit 42\n")
        self.recovery = (f"'{root}/home/.local/bin/latch' --state-dir '{state}' "
                         "serve -d (plus any --deny-exec or --headless-browsers flags you need)")
        dest = root / "home/.local/bin/latch"
        dest.parent.mkdir(parents=True)
        dest.write_text(old)
        dest.chmod(0o755)
        env = {**os.environ, "HOME": str(root / "home"), "PATH": f"{tools}:{os.environ['PATH']}"}
        result = subprocess.run(["sh", str(setup / "install-binary.sh"), "--state-dir", str(state),
                                 str(binary)], cwd=root, env=env, capture_output=True, text=True)
        calls = log.read_text().splitlines() if log.exists() else []
        return result, calls, dest

    def log(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        return Path(directory.name) / "calls"

    def test_a_managed_host_is_stopped_then_started_again_by_the_new_latch(self):
        log = self.log()
        # Older helper versions go while the host is stopped, before it starts again.
        prune = f'echo "0.1.0 (2) prune-helpers" >> "{log}"; echo \'{{"removed":[]}}\''
        new = fake_latch("0.1.0 (2)", log, prune=prune)
        result, calls, dest = self.upgrade(fake_latch("0.1.0 (1)", log), new, log)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(calls, ["0.1.0 (2) stop", "0.1.0 (2) prune-helpers",
                                 "0.1.0 (2) serve -d --again"])
        self.assertIn("started the host", result.stdout)
        self.assertIn("it starts again with the new latch once the install is done",
                      result.stdout, "the stop says it will start again after installation")
        self.assertNotIn("is stopped", result.stderr)
        self.assertIn('"0.1.0 (2)"', subprocess.check_output([str(dest), "--version"], text=True))

    def test_the_browser_sessions_a_stop_ended_are_counted(self):
        for ended, said in [(0, None), (1, "1 browser session was open on the host and ended"),
                            (3, "3 browser sessions were open on the host and ended")]:
            with self.subTest(ended=ended):
                log = self.log()
                stop = (f'echo "0.1.0 (2) stop" >> "{log}"; '
                        f"""echo '{{"stopped":true,"browser_sessions_ended":{ended}}}'""")
                new = fake_latch("0.1.0 (2)", log, stop=stop)
                result, _, _ = self.upgrade(fake_latch("0.1.0 (1)", log), new, log)
                self.assertEqual(result.returncode, 0, result.stderr)
                if said:
                    self.assertIn(said, result.stdout)
                else:
                    self.assertNotIn("browser session", result.stdout)

    def mac_upgrade(self, old_version, new_version, log, old_window="", new_window=""):
        """Installs an app whose latch says `new_version` over one whose
        latch says `old_version`, with no latch in the bin folder (the link
        is in another one, or none is)."""
        parent = ROOT / ".dev/tests"
        parent.mkdir(parents=True, exist_ok=True)
        directory = tempfile.TemporaryDirectory(dir=parent)
        self.addCleanup(directory.cleanup)
        root = Path(directory.name)
        state = root / "state"
        home = root / "home"
        setup, _, tools = fixture(root, state, "", system="Darwin", machine="arm64")
        (setup / "latch").unlink()
        # Camoufox already in place, so nothing is downloaded.
        seed_camoufox(setup, state)
        for app, version, window in [(setup / "Plow.app", new_version, new_window),
                                     (home / "Applications/Plow.app", old_version, old_window)]:
            (app / "Contents/MacOS").mkdir(parents=True)
            (app / "Contents/MacOS/latch").write_text(fake_latch(version, log))
            (app / "Contents/MacOS/latch").chmod(0o755)
            (app / "Contents/Frameworks").mkdir()
            (app / "Contents/Frameworks/libPlowLatchUI.dylib").write_text(window)
        (setup / "latch").symlink_to("Plow.app/Contents/MacOS/latch")
        env = {**os.environ, "HOME": str(home), "PATH": f"{tools}:{os.environ['PATH']}"}
        result = subprocess.run(["sh", str(setup / "install-binary.sh"), "--state-dir", str(state),
                                 str(setup / "latch")], cwd=root, env=env, capture_output=True, text=True)
        calls = log.read_text().splitlines() if log.exists() else []
        return result, calls, home / "Applications/Plow.app"

    def test_a_replaced_mac_app_restarts_its_host_found_through_the_app(self):
        """On macOS the app is what gets replaced, a new latch or only a new
        window: its host is stopped and started again even when no latch is
        in the bin folder."""
        for old, before, after in [("0.1.0 (1)", "", ""), ("0.1.0 (2)", "window-one\n", "window-two\n")]:
            with self.subTest(old=old, window=after):
                log = self.log()
                result, calls, app = self.mac_upgrade(old, "0.1.0 (2)", log, before, after)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(calls, ["0.1.0 (2) stop", "0.1.0 (2) serve -d --again"])
                self.assertIn('"0.1.0 (2)"', subprocess.check_output(
                    [str(app / "Contents/MacOS/latch"), "--version"], text=True))
                self.assertEqual((app / "Contents/Frameworks/libPlowLatchUI.dylib").read_text(), after)

    def test_a_failed_stop_changes_nothing(self):
        log = self.log()
        old = fake_latch("0.1.0 (1)", log)
        result, calls, dest = self.upgrade(old, fake_latch("0.1.0 (2)", log, stop_ok=False), log)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("nothing was changed", result.stderr)
        self.assertEqual(dest.read_text(), old)
        self.assertEqual(calls, ["0.1.0 (2) stop"], "tried, and nothing started")

    def test_a_host_that_does_not_start_again_says_how_to_start_it(self):
        log = self.log()
        new = fake_latch("0.1.0 (2)", log, start_ok=False)
        result, calls, _ = self.upgrade(fake_latch("0.1.0 (1)", log), new, log)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn(f"is stopped; start once with: {self.recovery}", result.stderr)
        self.assertEqual(calls, ["0.1.0 (2) stop", "0.1.0 (2) serve -d --again"])

    def test_a_later_step_that_fails_leaves_the_command_that_starts_the_host(self):
        log = self.log()
        result, calls, _ = self.upgrade(fake_latch("0.1.0 (1)", log), fake_latch("0.1.0 (2)", log),
                                        log, engines_fail=True)
        self.assertEqual(result.returncode, 42, result.stdout + result.stderr)
        # The Mac app finishes an install that lacks gog or the Messages
        # reader: one cut off in its browser download must still lack them.
        self.assertNotIn("gog 1.0 already installed", result.stdout)
        self.assertIn(f"is stopped; start once with: {self.recovery}", result.stderr)
        self.assertEqual(calls, ["0.1.0 (2) stop"])

    def test_a_host_in_a_terminal_is_stopped_and_the_owner_told_to_serve_again(self):
        # `serve --foreground`, then an attached `latch serve`.
        for managed, attached in [(False, False), (True, True)]:
            log = self.log()
            new = fake_latch("0.1.0 (2)", log, managed=managed, attached=attached)
            result, calls, _ = self.upgrade(fake_latch("0.1.0 (1)", log), new, log)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(calls, ["0.1.0 (2) stop"], "never started again in the background")
            self.assertIn("ran in a terminal and was stopped: run `latch serve` there again",
                          result.stdout)

    def test_a_host_the_new_latch_cannot_reach_is_left_to_its_owner_and_the_install_goes_on(self):
        # An older protocol's host (build 121's) runs on. The latch there is
        # 132, whose stop never reaches it (here: it fails), or 121, which
        # has no stop at all. Neither is asked.
        stuck = 'echo "{version} stop" >> "{log}"; sleep 1; exit 1'
        unknown = "echo \"error: unrecognized subcommand 'stop'\" >&2; exit 2"
        for installed, stop in [("0.1.0 (132)", stuck), ("0.1.0 (121)", unknown)]:
            log = self.log()
            old = fake_latch(installed, log, stop=stop.format(version=installed, log=log))
            new = fake_latch("0.1.0 (2)", log, managed=False, other_version=True)
            result, calls, dest = self.upgrade(old, new, log)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(calls, [], "nothing was stopped, by either latch")
            self.assertIn("install-binary.sh: a host from another latch version\n", result.stdout)
            self.assertIn('"0.1.0 (2)"',
                          subprocess.check_output([str(dest), "--version"], text=True))

    def test_no_host_or_the_same_version_stops_nothing(self):
        for old_version, running in [("0.1.0 (1)", False), ("0.1.0 (2)", True)]:
            log = self.log()
            old = fake_latch(old_version, log)
            new = fake_latch("0.1.0 (2)", log, running=running)
            result, calls, _ = self.upgrade(old, new, log)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(calls, [])


class MacAppFolder(unittest.TestCase):
    """Where the app goes: /Applications (a folder standing in for it) when
    this user can write there and no other user's copy is there, else
    ~/Applications; and this user's copy in the other folder goes."""

    def install(self, shared="writable", own=None, host="none", cut_short=False,
                login_item="not_registered", window=None, another_app=None, engines_fail_first=False,
                arrives=None, legacy=None, legacy_id="co.plow.latch.cli", client_only=False,
                may_update=True, previous=None, interrupted=False, migrate_ok=True,
                another_id="co.plow.domo-desktop", taken=(), rename_refused=False):
        """Installs an app whose latch says 0.1.0 (2), with `own` the version
        of a copy in ~/Applications already, if any (`cut_short`: moved aside
        by a run cut short), and `host` a host on the state folder ("none",
        "managed", or "other_version"), and the login item as the new app's
        latch reports it. `window`, if given, is the pid macOS gives for a
        window open from the ~/Applications copy, or from `another_app`'s.
        `another_app`, if given, is the folder ("shared" or "own") holding
        another app named Plow.app, with a bundle id that isn't
        latch's, or `another_id`. `taken` names folders already in the
        stand-in /Applications. `rename_refused` makes `mv` of the Plow.app
        there fail.
        `engines_fail_first` runs the install once before, stopped
        by its browser engines. `arrives`, if given, is the name of an
        unrelated folder that gets to ~/Applications while they install.
        `legacy`, if given, is the folder ("shared" or "own") holding Plow
        Latch.app, the app's name through build 217, with bundle id
        `legacy_id` and a latch that says 0.1.0 (1); `window` is then open
        from it. `client_only` installs with --client-only, whose new latch's
        `may-update` says `may_update`.
        Returns the result, the stops, starts and opens, HOME and the
        stand-in /Applications."""
        parent = ROOT / ".dev/tests"
        parent.mkdir(parents=True, exist_ok=True)
        directory = tempfile.TemporaryDirectory(dir=parent)
        self.addCleanup(directory.cleanup)
        root = Path(directory.name)
        state, home, applications = root / "state", root / "home", root / "Applications"
        log = root / "calls"
        setup, _, tools = fixture(root, state, "", system="Darwin", machine="arm64")
        (setup / "latch").unlink()
        seed_camoufox(setup, state)
        new = fake_latch("0.1.0 (2)", log, running=host != "none", managed=host == "managed",
                         other_version=host == "other_version", login_item=login_item,
                         may_update=may_update, migrate_ok=migrate_ok)

        def write_app(app, latch, bundle_id="co.plow.latch.cli", version=None):
            (app / "Contents/MacOS").mkdir(parents=True)
            (app / "Contents/MacOS/latch").write_text(latch)
            (app / "Contents/MacOS/latch").chmod(0o755)
            info = {"CFBundleIdentifier": bundle_id}
            if version:
                info["CFBundleVersion"] = version
            (app / "Contents/Info.plist").write_bytes(plistlib.dumps(info))

        write_app(setup / "Plow.app", new)
        if own:
            write_app(home / "Applications/Plow.app", new if own == "0.1.0 (2)" else fake_latch(own, log), version=previous)
        if previous:
            (state / "host.json").write_text('{"allow_local_browsing":true}')
        (setup / "latch").symlink_to("Plow.app/Contents/MacOS/latch")
        if cut_short:
            (home / "Applications/Plow.app").rename(home / "Applications/Plow.app.old")
        if shared == "writable":
            applications.mkdir()
        elif shared == "linked":
            applications.mkdir()
            home.mkdir()
            (home / "Applications").symlink_to(applications)
        elif shared == "read-only":
            applications.mkdir(mode=0o555)
            self.addCleanup(applications.chmod, 0o755)
        elif shared == "another user's":
            # A copy this user doesn't own: the root folder stands in for it.
            applications.mkdir()
            (applications / "Plow.app").symlink_to("/")
        if interrupted:
            write_app(applications / "Plow.app.old", fake_latch("0.1.0 (226)", log), version=226)
        window_app = home / "Applications/Plow.app"
        if another_app:
            window_app = applications / "Plow.app" if another_app == "shared" else window_app
            (window_app / "Contents/MacOS").mkdir(parents=True)
            (window_app / "Contents/MacOS/Plow").write_text("#!/bin/sh\n")
            (window_app / "Contents/Info.plist").write_bytes(
                plistlib.dumps({"CFBundleIdentifier": another_id}))
        for name in taken:
            (applications / name).mkdir()
        if rename_refused:
            (tools / "mv").write_text(
                f'#!/bin/sh\n[ "$1" != {shlex.quote(str(applications / "Plow.app"))} ] || exit 1\n'
                'exec /bin/mv "$@"\n')
            (tools / "mv").chmod(0o755)
        if legacy:
            window_app = (applications if legacy == "shared" else home / "Applications") / "Plow Latch.app"
            write_app(window_app, fake_latch("0.1.0 (1)", log), legacy_id)
        # What macOS says is open from an app folder, and opening one; and
        # plutil, reading an app's bundle id.
        (tools / "lsappinfo").write_text(
            '#!/bin/sh\n'
            f'if [ "$1" = find ] && [ "$2" = {shlex.quote(f"bundlepath={window_app}")} ] '
            f'&& [ -n "{window or ""}" ]; then echo \'ASN:0x0-0x1-"Plow_Latch":\'; fi\n'
            f'if [ "$1" = info ]; then echo "    pid = {window} !cgsConnection"; fi\n')
        (tools / "open").write_text(f'#!/bin/sh\necho "open $*" >> {shlex.quote(str(log))}\n')
        (tools / "plutil").write_text(
            "#!/usr/bin/env python3\n"
            "import plistlib, sys\n"
            "_, extract, key, raw, out, dash, path = sys.argv\n"
            "assert (extract, raw, out, dash) == ('-extract', 'raw', '-o', '-'), sys.argv\n"
            "try:\n"
            "    print(plistlib.load(open(path, 'rb'))[key])\n"
            "except (OSError, KeyError, plistlib.InvalidFileException):\n"
            "    sys.exit(1)\n")
        for tool in ["lsappinfo", "open", "plutil"]:
            (tools / tool).chmod(0o755)
        env = {**os.environ, "HOME": str(home), "LATCH_APPLICATIONS": str(applications),
               "PATH": f"{tools}:{os.environ['PATH']}"}
        args = ["sh", str(setup / "install-binary.sh"), "--state-dir", str(state), str(setup / "latch")]
        if client_only:
            args.insert(2, "--client-only")
        if engines_fail_first:
            engines = setup / "browser-engines.sh"
            engines.rename(setup / "engines")
            engines.write_text("exit 42\n")
            self.assertEqual(subprocess.run(args, cwd=root, env=env, capture_output=True).returncode, 42)
            (setup / "engines").rename(engines)
        if arrives:
            (setup / "browser-engines.sh").write_text(f'mkdir -p "$HOME/Applications/{arrives}/theirs"\n')
        result = subprocess.run(args, cwd=root, env=env, capture_output=True, text=True)
        calls = log.read_text().splitlines() if log.exists() else []
        return result, calls, home, applications

    def test_only_pre_switch_apps_migrate_safari(self):
        for build, interrupted in [(223, False), (225, False), (226, False), (232, False), (225, True)]:
            result, calls, *_ = self.install(own="0.1.0 (1)", previous=build, interrupted=interrupted)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual("migrate" in calls, build < 226 and not interrupted)

    def test_failed_safari_migration_still_installs_and_restarts_the_host(self):
        result, calls, home, applications = self.install(
            own="0.1.0 (223)", previous=223, host="managed", migrate_ok=False)
        self.assert_installed_in(applications, home, result)
        self.assertEqual(calls, ["0.1.0 (2) stop", "migrate", "0.1.0 (2) serve -d --again"])
        self.assertIn("could not confirm whether agents’ Safari access carried over", result.stdout)

    def assert_installed_in(self, folder, home, result):
        self.assertEqual(result.returncode, 0, result.stderr)
        app = folder / "Plow.app"
        link = home / ".local/bin/latch"
        self.assertEqual(os.readlink(link), str(app / "Contents/MacOS/latch"))
        self.assertIn('"0.1.0 (2)"', subprocess.check_output([str(link), "--version"], text=True))
        self.assertIn(f"installed Plow.app to {app}", result.stdout)

    def test_a_first_install_goes_to_applications_when_this_user_can_write_there(self):
        result, calls, home, applications = self.install()
        self.assert_installed_in(applications, home, result)
        self.assertFalse((home / "Applications").exists())
        self.assertEqual(calls, [])

    def test_an_install_stays_when_the_users_folder_is_a_link_to_applications(self):
        result, _, home, applications = self.install(shared="linked")
        self.assert_installed_in(applications, home, result)

    def test_a_first_install_goes_to_the_users_own_folder_otherwise(self):
        if os.geteuid() == 0:
            self.skipTest("root writes and owns everything")
        for shared in ["absent", "read-only", "another user's"]:
            with self.subTest(shared=shared):
                result, _, home, applications = self.install(shared=shared)
                self.assert_installed_in(home / "Applications", home, result)
                if shared == "another user's":
                    self.assertIn(f"{applications}/Plow.app is another user's; installing to "
                                  f"{home}/Applications, for this user only", result.stdout)
                    self.assertTrue((applications / "Plow.app").is_symlink())
                else:
                    self.assertFalse((applications / "Plow.app").exists())

    def test_an_install_moves_the_users_copy_and_its_host_to_applications(self):
        # A new latch, or the same one installed again: either way the host
        # running from ~/Applications is stopped, the copy there goes (with
        # what a run cut short left beside it), and the host starts again
        # from /Applications.
        for own in ["0.1.0 (1)", "0.1.0 (2)"]:
            with self.subTest(own=own):
                result, calls, home, applications = self.install(own=own, host="managed")
                self.assertEqual(result.returncode, 0, result.stderr)
                link = home / ".local/bin/latch"
                self.assertEqual(os.readlink(link),
                                 str(applications / "Plow.app/Contents/MacOS/latch"))
                self.assertEqual(calls, ["0.1.0 (2) stop", "0.1.0 (2) serve -d --again"])
                self.assertEqual(list((home / "Applications").iterdir()), [])
                self.assertIn(f"removed {home}/Applications/Plow.app", result.stdout)
                self.assertEqual([path.name for path in applications.iterdir()], ["Plow.app"])

    def test_a_login_item_on_for_the_copy_that_goes_is_turned_on_again_for_the_new_one(self):
        # macOS keeps it for the copy it was turned on in. Turning it on runs
        # it once, so it comes after the host is started again.
        for login_item, again in [("enabled", True), ("not_registered", False),
                                  ("requires_approval", False)]:
            with self.subTest(login_item=login_item):
                result, calls, home, applications = self.install(own="0.1.0 (1)", host="managed",
                                                                 login_item=login_item)
                self.assert_installed_in(applications, home, result)
                self.assertEqual(calls, ["0.1.0 (2) stop", "0.1.0 (2) serve -d --again"]
                                 + (["0.1.0 (2) login-item --again"] if again else []))
                said = f"Start when you log in now starts latch from {applications}/Plow.app"
                self.assertEqual(said in result.stdout, again, result.stdout)

    def test_a_login_item_is_turned_on_again_by_the_rerun_of_an_install_that_failed(self):
        result, calls, home, _ = self.install(own="0.1.0 (1)", login_item="enabled",
                                              engines_fail_first=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(calls, ["0.1.0 (2) login-item --again"])
        self.assertFalse((home / "Applications/Plow.app").exists())

    def window(self, command):
        """The pid of `command` run as an app is: not this test's child, so
        launchd, not this test, reaps it once it ends."""
        pid = int(subprocess.run(["sh", "-c", f"{command} >/dev/null 2>&1 & echo $!"],
                                 capture_output=True, text=True, check=True).stdout)
        self.addCleanup(lambda: self.is_running(pid) and os.kill(pid, signal.SIGKILL))
        return pid

    @staticmethod
    def is_running(pid):
        try:
            os.kill(pid, 0)
        except ProcessLookupError:
            return False
        return True

    def test_a_window_open_from_the_copy_that_goes_is_quit_and_opened_from_the_new_one(self):
        # The window runs its own copy's latch by path, so it would be left
        # with a latch that is gone.
        window = self.window("sleep 60")
        result, calls, home, applications = self.install(own="0.1.0 (1)", host="managed",
                                                         window=window)
        self.assert_installed_in(applications, home, result)
        self.assertFalse(self.is_running(window))
        self.assertEqual(calls, ["0.1.0 (2) stop", "0.1.0 (2) serve -d --again",
                                 f"open {applications}/Plow.app"])
        self.assertFalse((home / "Applications/Plow.app").exists())

    def test_a_window_that_does_not_quit_keeps_the_copy_it_runs_from(self):
        window = self.window("trap '' TERM; sleep 60")
        result, calls, home, applications = self.install(own="0.1.0 (1)", window=window)
        self.assert_installed_in(applications, home, result)
        self.assertTrue(self.is_running(window))
        self.assertTrue((home / "Applications/Plow.app/Contents/MacOS/latch").exists())
        self.assertIn("since Plow's window from it did not quit", result.stdout)
        self.assertFalse(any(call.startswith("open") for call in calls), calls)

    def test_a_window_open_from_the_app_replaced_in_place_is_quit_and_opened_again(self):
        # The window keeps running the app it was opened from, so a new
        # window would show only once it is opened again, with no arguments:
        # it goes back to its own state folder, not the one this install was
        # given. An app installed again unchanged leaves it alone.
        for own, replaced in [("0.1.0 (1)", True), ("0.1.0 (2)", False)]:
            with self.subTest(own=own):
                window = self.window("sleep 60")
                result, calls, home, _ = self.install(shared="absent", own=own, host="managed",
                                                      window=window)
                self.assertEqual(result.returncode, 0, result.stderr)
                installed = home / "Applications/Plow.app"
                self.assertEqual(self.is_running(window), not replaced)
                opened = f"open {installed}"
                self.assertEqual(opened in calls, replaced, calls)
                self.assertEqual(f"opened Plow's window again from {installed}" in result.stdout,
                                 replaced, result.stdout)

    def test_a_window_that_does_not_quit_for_an_in_place_update_is_left_to_the_user(self):
        window = self.window("trap '' TERM; sleep 60")
        result, calls, home, _ = self.install(shared="absent", own="0.1.0 (1)", window=window)
        self.assert_installed_in(home / "Applications", home, result)
        self.assertTrue(self.is_running(window))
        self.assertIn("Plow's window did not quit; quit it and open Plow again to see the new version",
                      result.stdout)
        self.assertFalse(any(call.startswith("open") for call in calls), calls)

    def test_a_copy_a_run_cut_short_left_aside_in_the_users_folder_goes_too(self):
        result, _, home, applications = self.install(own="0.1.0 (1)", cut_short=True)
        self.assert_installed_in(applications, home, result)
        self.assertEqual(list((home / "Applications").iterdir()), [])

    def test_another_app_named_plow_is_left_running_and_in_place(self):
        # An app by latch's name that isn't latch: latch goes in the other folder and never quits, moves
        # or removes it.
        for another_app in ["shared", "own"]:
            with self.subTest(another_app=another_app):
                window = self.window("sleep 60")
                result, calls, home, applications = self.install(another_app=another_app,
                                                                 window=window)
                shared_app = applications / "Plow.app"
                own_app = home / "Applications/Plow.app"
                theirs, ours = (shared_app, own_app) if another_app == "shared" else (own_app, shared_app)
                self.assert_installed_in(ours.parent, home, result)
                self.assertTrue(self.is_running(window))
                self.assertTrue((theirs / "Contents/MacOS/Plow").exists())
                self.assertEqual(plistlib.loads((theirs / "Contents/Info.plist").read_bytes()),
                                 {"CFBundleIdentifier": "co.plow.domo-desktop"})
                self.assertEqual(calls, [])
                if another_app == "shared":
                    self.assertIn(f"{theirs} is a different app; leaving it in place and "
                                  f"installing to {home}/Applications, for this user only",
                                  result.stdout)

    def assert_renamed(self, applications, aside, result):
        old = applications / aside
        self.assertTrue((old / "Contents/MacOS/Plow").exists())
        self.assertIn(f"renamed the retired Plow desktop app from {applications}/Plow.app to {old}\n",
                      result.stdout)

    def test_the_retired_desktop_app_is_renamed_and_latch_takes_its_name(self):
        # A first install, and an update of a Mac that has latch in
        # ~/Applications because of the retired app.
        for own in [None, "0.1.0 (1)"]:
            with self.subTest(own=own):
                result, calls, home, applications = self.install(
                    own=own, host="managed" if own else "none", login_item="enabled",
                    another_app="shared", another_id="co.plow.app")
                self.assert_installed_in(applications, home, result)
                self.assert_renamed(applications, "Plow (old).app", result)
                self.assertFalse((home / "Applications/Plow.app").exists())
                self.assertEqual(calls, ["0.1.0 (2) stop", "0.1.0 (2) serve -d --again",
                                         "0.1.0 (2) login-item --again"] if own else [])

    def test_the_retired_desktop_app_takes_a_free_name(self):
        taken = ["Plow (old).app", "Plow (old 2).app"]
        result, _, home, applications = self.install(another_app="shared", another_id="co.plow.app",
                                                     taken=taken)
        self.assert_installed_in(applications, home, result)
        self.assert_renamed(applications, "Plow (old 3).app", result)
        self.assertEqual([list((applications / name).iterdir()) for name in taken], [[], []])

    def test_a_retired_desktop_app_that_cannot_be_renamed_is_left_in_place(self):
        for running in [True, False]:
            with self.subTest(running=running):
                window = self.window("sleep 60") if running else None
                result, _, home, applications = self.install(
                    another_app="shared", another_id="co.plow.app", window=window, rename_refused=not running)
                self.assert_installed_in(home / "Applications", home, result)
                self.assertTrue((applications / "Plow.app/Contents/MacOS/Plow").exists())
                self.assertEqual([path.name for path in applications.iterdir()], ["Plow.app"])
                said = "is running, so it was not renamed" if running else "could not rename"
                self.assertIn(said, result.stdout)
                if running:
                    self.assertTrue(self.is_running(window))

    def test_what_gets_to_the_users_folder_during_an_install_is_left_there(self):
        for own, arrives in [(None, "Plow.app"), (None, "Plow.app.old"), ("0.1.0 (1)", "Plow.app.new")]:
            with self.subTest(own=own, arrives=arrives):
                window = self.window("sleep 60")
                result, _, home, applications = self.install(own=own, arrives=arrives, window=window)
                self.assert_installed_in(applications, home, result)
                self.assertTrue((home / "Applications" / arrives / "theirs").exists())
                self.assertEqual((home / "Applications/Plow.app").exists(), arrives == "Plow.app" or own is not None)
                self.assertTrue(self.is_running(window))
                self.assertIn(f"{home}/Applications/{arrives} is not latch's app", result.stdout)

    def test_another_app_in_the_only_folder_latch_can_use_stops_the_install(self):
        window = self.window("sleep 60")
        result, calls, home, _ = self.install(shared="absent", another_app="own", window=window)
        theirs = home / "Applications/Plow.app"
        self.assertNotEqual(result.returncode, 0, result.stdout)
        self.assertIn(f"install-binary.sh: {theirs} is a different app, so nothing was installed; "
                      f"move it out of {home}/Applications, then install again\n", result.stderr)
        self.assertTrue(self.is_running(window))
        self.assertTrue((theirs / "Contents/MacOS/Plow").exists())
        self.assertFalse((home / ".local/bin/latch").exists())
        self.assertEqual(calls, [])

    def test_a_host_the_new_latch_cannot_stop_keeps_the_copy_it_may_run_from(self):
        result, calls, home, applications = self.install(own="0.1.0 (1)", host="other_version")
        self.assert_installed_in(applications, home, result)
        self.assertEqual(calls, [])
        self.assertTrue((home / "Applications/Plow.app/Contents/MacOS/latch").exists())
        self.assertIn(f"left {home}/Applications/Plow.app in place", result.stdout)


    def test_plow_latch_app_goes_for_plow_app_with_its_host_login_item_and_window(self):
        # An install from build 217 or older, under the app's old name, in
        # either folder, or in both when they are one.
        for legacy, shared in [("shared", "writable"), ("own", "writable"), ("shared", "linked")]:
            with self.subTest(legacy=legacy, shared=shared):
                window = self.window("sleep 60")
                result, calls, home, applications = self.install(
                    shared=shared, legacy=legacy, host="managed", login_item="enabled", window=window)
                self.assert_installed_in(applications, home, result)
                old = (applications if legacy == "shared" else home / "Applications") / "Plow Latch.app"
                self.assertFalse(old.exists())
                self.assertFalse(self.is_running(window))
                self.assertEqual(calls, ["0.1.0 (2) stop", "0.1.0 (2) serve -d --again",
                                         "0.1.0 (2) login-item --again",
                                         f"open {applications}/Plow.app"])
                self.assertIn(f"removed {old}; {applications}/Plow.app replaces it", result.stdout)
                self.assertEqual([path.name for path in applications.iterdir()], ["Plow.app"])

    def test_a_client_only_install_removes_no_app_the_new_latch_may_not_replace(self):
        # `latch update` from a build that knows only Plow.app hands over to
        # this installer; the new latch, which knows Plow Latch.app too, says
        # whether a host on another state folder may run from it.
        for may_update in [False, True]:
            with self.subTest(may_update=may_update):
                result, calls, home, applications = self.install(legacy="shared", client_only=True,
                                                                 may_update=may_update)
                self.assertEqual((applications / "Plow Latch.app").exists(), not may_update)
                self.assertEqual((applications / "Plow.app").exists(), may_update)
                self.assertEqual(calls, [])
                if may_update:
                    self.assert_installed_in(applications, home, result)
                else:
                    self.assertNotEqual(result.returncode, 0, result.stdout)
                    self.assertIn('{"code":"owner_only"}', result.stderr)
                    self.assertIn("nothing was installed (see above)", result.stderr)

    def test_another_app_named_plow_latch_is_left_running_and_in_place(self):
        window = self.window("sleep 60")
        result, calls, home, applications = self.install(legacy="shared", legacy_id="co.example.other",
                                                         host="managed", window=window)
        self.assert_installed_in(applications, home, result)
        self.assertTrue((applications / "Plow Latch.app/Contents/MacOS/latch").exists())
        self.assertTrue(self.is_running(window))
        self.assertEqual(calls, [])


class MessagesReaderInstall(unittest.TestCase):
    def test_a_mac_install_puts_the_reader_in_this_latchs_plugin_folder(self):
        parent = ROOT / ".dev/tests"
        parent.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=parent) as directory:
            root = Path(directory)
            state = root / "state"
            # What a latch says to --version: one line of JSON.
            script = '#!/bin/sh\necho \'{"version":"9.9.9 (fixture)"}\'\n'
            setup, _, tools = fixture(root, state, script, system="Darwin", machine="arm64")
            (setup / "latch-messages").write_bytes(b"reader-fixture")
            # A Mac install also puts Camoufox in place: one already there.
            seed_camoufox(setup, state)
            args = ["sh", str(setup / "install-binary.sh"), "--state-dir", str(state),
                    "--bin-dir", str(root / "bin")]
            env = {**os.environ, "HOME": str(root / "home"), "PATH": f"{tools}:{os.environ['PATH']}"}
            result = subprocess.run(args, cwd=root, env=env, capture_output=True, text=True)
            self.assertEqual(result.returncode, 0, result.stderr)
            reader = state / "plugins/messages/9.9.9/latch-messages"
            self.assertEqual(reader.read_bytes(), b"reader-fixture")
            self.assertTrue(os.access(reader, os.X_OK))


class ReleaseArchive(unittest.TestCase):
    def test_an_archive_carries_the_license_its_notice_and_the_texts_notice_names(self):
        version, target = "v0.0.0-license-test", "x86_64-unknown-linux-musl"
        folder = f"latch-{version}-{target}"
        self.addCleanup(shutil.rmtree, ROOT / "dist" / folder, ignore_errors=True)
        self.addCleanup(lambda: (ROOT / "dist" / f"{folder}.tar.gz").unlink(missing_ok=True))
        with tempfile.TemporaryDirectory() as directory:
            binary = Path(directory) / "latch"
            binary.write_bytes(b"latch-fixture")
            result = subprocess.run(["sh", str(ROOT / "scripts/package-release.sh"), version, target, str(binary)],
                                    capture_output=True, text=True)
            self.assertEqual(result.returncode, 0, result.stderr)
        with tarfile.open(ROOT / "dist" / f"{folder}.tar.gz") as tar:
            names = set(tar.getnames())
            texts = ["LICENSE", "NOTICE"] + sorted(p.name for p in (ROOT / "latch").glob("LICENSE-*"))
            for name in texts:
                self.assertIn(f"{folder}/{name}", names)
            self.assertEqual(tar.extractfile(f"{folder}/LICENSE").read(), (ROOT / "LICENSE").read_bytes())
            notice = tar.extractfile(f"{folder}/NOTICE").read().decode()
        # Every license text NOTICE names is in the archive beside it.
        for named in set(re.findall(r"LICENSE-[A-Za-z]+", notice)):
            self.assertIn(f"{folder}/{named}", names)


def link_basic_tools(folder):
    """The everyday tools the installers use, linked into `folder`: as a
    PATH of its own it has no package manager, unzip, Xvfb or bwrap. Its
    cat reads the kernel's AppArmor user-namespace setting as 0, so no
    AppArmor profile is loaded, whatever the machine running the test says."""
    for name in ["sh", "dirname", "sed", "cksum", "mkdir", "mktemp", "cp", "mv", "rm",
                 "cut", "id", "chmod", "grep", "tr", "sha256sum", "shasum", "perl"]:
        found = shutil.which(name)
        if found:
            (folder / name).symlink_to(found)
    tool(folder, "cat", f"""case "$1" in
  /proc/sys/kernel/apparmor_restrict_unprivileged_userns) echo 0 ;;
  *) exec "{shutil.which("cat")}" "$@" ;;
esac
""")


def tool(folder, name, body):
    path = folder / name
    path.write_text("#!/bin/sh\n" + body)
    path.chmod(0o755)


class PathProfile(unittest.TestCase):
    """The binary directory put on PATH by one line in the shell's login
    profile, when it isn't there already and nothing says to leave it."""

    LINE = 'export PATH="$HOME/.local/bin:$PATH"  # added by latch\'s installer'

    def setUp(self):
        parent = ROOT / ".dev/tests"
        parent.mkdir(parents=True, exist_ok=True)
        self.directory = tempfile.TemporaryDirectory(dir=parent)
        self.root = Path(self.directory.name)
        self.home = self.root / "home"
        self.home.mkdir()

    def tearDown(self):
        self.directory.cleanup()

    def install(self, *options, system="Darwin", shell="/bin/zsh", path=None):
        """A first install on a fresh `system` whose login shell is `shell`."""
        root = self.root / f"run-{len(list(self.root.glob('run-*')))}"
        root.mkdir()
        state = root / "state"
        setup, binary, tools = fixture(root, state, "#!/bin/sh\necho installed-fixture\n",
                                       system=system, macos="15.0")
        tool(tools, "bwrap", "")
        env = {**os.environ, "HOME": str(self.home), "SHELL": shell,
               "PATH": f"{tools}:{path or os.environ['PATH']}"}
        env.pop("ZDOTDIR", None)
        result = subprocess.run(["sh", str(setup / "install-binary.sh"), "--state-dir", str(state),
                                 "--no-browser", *options, str(binary)],
                                cwd=root, env=env, capture_output=True, text=True,
                                stdin=subprocess.DEVNULL)
        self.assertEqual(result.returncode, 0, result.stderr)
        return result

    def profiles(self):
        return sorted(p.name for p in self.home.iterdir() if p.is_file())

    def runs_latch(self, profile):
        """A login shell that reads `profile` finds the installed latch by name."""
        found = subprocess.run(["sh", "-c", f'. "{profile}" && command -v latch'],
                               env={"HOME": str(self.home), "PATH": "/usr/bin:/bin"},
                               capture_output=True, text=True)
        self.assertEqual(found.stdout.strip(), str(self.home / ".local/bin/latch"), found.stderr)

    def test_a_fresh_mac_gets_a_zprofile_with_the_line_once(self):
        first = self.install()
        zprofile = self.home / ".zprofile"
        self.assertEqual(zprofile.read_text(), self.LINE + "\n")
        self.assertIn(f"added {self.home}/.local/bin to your PATH in {zprofile}", first.stdout)
        self.assertIn('to run latch in this terminal now: export PATH="$HOME/.local/bin:$PATH"',
                      first.stdout)
        self.runs_latch(zprofile)

        again = self.install()
        self.assertEqual(zprofile.read_text(), self.LINE + "\n")
        self.assertIn(f"{zprofile} already puts", again.stdout)

    def test_a_profile_without_a_last_newline_keeps_its_last_line(self):
        zprofile = self.home / ".zprofile"
        zprofile.write_text("alias ll='ls -l'")
        self.install()
        self.assertEqual(zprofile.read_text(), "alias ll='ls -l'\n" + self.LINE + "\n")

    def test_nothing_changes_when_told_not_to_or_already_on_path(self):
        for options, path in [(["--no-modify-path"], None), (["--client-only"], None),
                              (["--non-interactive"], None),
                              ([], f"{self.home}/.local/bin:{os.environ['PATH']}")]:
            result = self.install(*options, path=path)
            self.assertEqual(self.profiles(), [], options)
            said = 'add {}/.local/bin to your PATH to run latch by name: export PATH="$HOME/.local/bin:$PATH"'
            self.assertEqual(said.format(self.home) in result.stdout, path is None, options)

    def test_linux_bash_gets_the_line_in_bashrc_and_its_login_profile(self):
        self.install(system="Linux", shell="/bin/bash")
        self.assertEqual(self.profiles(), [".bashrc", ".profile"])
        for name in self.profiles():
            self.assertEqual((self.home / name).read_text(), self.LINE + "\n")
        self.runs_latch(self.home / ".profile")
        self.install(system="Linux", shell="/bin/bash")
        for name in self.profiles():
            self.assertEqual((self.home / name).read_text().count(self.LINE), 1, name)

    def test_linux_bash_with_a_bash_profile_uses_it_in_place_of_profile(self):
        (self.home / ".bash_profile").write_text("# mine\n")
        self.install(system="Linux", shell="/bin/bash")
        self.assertEqual(self.profiles(), [".bash_profile", ".bashrc"])
        self.assertEqual((self.home / ".bash_profile").read_text(), "# mine\n" + self.LINE + "\n")

    def test_another_shell_is_told_what_to_add(self):
        result = self.install(system="Linux", shell="/usr/bin/fish")
        self.assertEqual(self.profiles(), [])
        self.assertIn(f"add {self.home}/.local/bin to your PATH to run latch by name", result.stdout)

    def test_a_bin_directory_outside_home_is_written_as_itself_quoted(self):
        bin_dir = self.root / 'odd $dir "x"'
        result = self.install("--bin-dir", str(bin_dir))
        line = (self.home / ".zprofile").read_text()
        self.assertEqual(line, 'export PATH="{}:$PATH"  # added by latch\'s installer\n'.format(
            str(bin_dir).replace("$", "\\$").replace('"', '\\"')), result.stdout)
        found = subprocess.run(["sh", "-c", f'. "{self.home}/.zprofile" && command -v latch'],
                               env={"HOME": str(self.home), "PATH": "/usr/bin:/bin"},
                               capture_output=True, text=True)
        self.assertEqual(found.stdout.strip(), str(bin_dir / "latch"), found.stderr)


class BrowserEngines(unittest.TestCase):
    """install-binary.sh's engine choice, and browser-engines.sh installing Chrome for
    Testing from a local, hash-checked fixture."""

    def setUp(self):
        parent = ROOT / ".dev/tests"
        parent.mkdir(parents=True, exist_ok=True)
        self.directory = tempfile.TemporaryDirectory(dir=parent)
        self.root = Path(self.directory.name)
        self.tools = self.root / "tools"
        self.tools.mkdir()
        self.env = {**os.environ, "HOME": str(self.root / "home"),
                    "PATH": f"{self.tools}:{os.environ['PATH']}"}

    def tearDown(self):
        self.directory.cleanup()

    def engines_chosen(self, *options, system="FixtureOS"):
        """The engines install-binary.sh hands browser-engines.sh on `system`, or None if it
        runs none."""
        setup = self.root / "setup"
        shutil.rmtree(setup, ignore_errors=True)
        (setup / "src/google").mkdir(parents=True)
        shutil.copyfile(ROOT / "latch/install-binary.sh", setup / "install-binary.sh")
        shutil.copyfile(ROOT / "latch/install-packages.sh", setup / "install-packages.sh")
        tool(setup, "latch", "echo installed-fixture\n")
        state = self.root / "state"
        seed_gog(setup, state)
        chosen = self.root / "chosen"
        chosen.unlink(missing_ok=True)
        tool(setup, "browser-engines.sh", f'shift 2\necho "$@" > "{chosen}"\n')
        tool(self.tools, "uname", f'case "$1" in -s) echo {system};; -m) echo x86_64;; esac\n')
        # Linux's sandbox is in place already: nothing asks for root.
        tool(self.tools, "bwrap", "")
        tool(self.tools, "sw_vers", "echo 26.0\n")
        result = subprocess.run(["sh", str(setup / "install-binary.sh"), "--state-dir", str(state),
                                 *options, str(setup / "latch")],
                                cwd=self.root, env=self.env, capture_output=True, text=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        return chosen.read_text().strip() if chosen.exists() else None

    def test_camoufox_by_default_none_with_no_browser_or_the_ones_named(self):
        for system in ["Darwin", "Linux"]:
            self.assertEqual(self.engines_chosen(system=system), "camoufox", system)
        self.assertEqual(self.engines_chosen("--browser", "chrome"), "chrome")
        self.assertIsNone(self.engines_chosen("--no-browser"))
        self.assertEqual(self.engines_chosen("--browser", "camoufox"), "camoufox")
        self.assertEqual(self.engines_chosen("--browser", "chrome", "--browser", "camoufox"),
                         "chrome camoufox")

    def test_no_browser_and_browser_together_or_an_unknown_engine_are_refused(self):
        for options, says in ((["--no-browser", "--browser", "chrome"], "both"),
                              (["--browser", "firefox"], "usage")):
            result = subprocess.run(["sh", str(ROOT / "latch/install-binary.sh"), *options],
                                    env=self.env, capture_output=True, text=True)
            self.assertNotEqual(result.returncode, 0, options)
            self.assertIn(says, result.stderr, options)

    def chrome_fixture(self, tools, machine="aarch64", key="linux_arm64", folder="chrome-linux-arm64"):
        """A browser-engines.sh beside a pin for a local CfT archive, on a
        Linux machine whose curl serves only that archive. Returns the
        script's folder, the archive, and the file listing each download."""
        setup = self.root / "engines"
        (setup / "src/browser").mkdir(parents=True)
        shutil.copyfile(ROOT / "latch/browser-engines.sh", setup / "browser-engines.sh")
        shutil.copyfile(ROOT / "latch/install-packages.sh", setup / "install-packages.sh")
        archive = self.root / "cft.zip"
        with zipfile.ZipFile(archive, "w") as zip_file:
            zip_file.writestr(f"{folder}/chrome", "#!/bin/sh\n")
        digest = hashlib.sha256(archive.read_bytes()).hexdigest()
        # The pin's fixed shape, as browser-engines.sh reads it with sed.
        (setup / "src/browser/cft.json").write_text(f"""{{
  "version": "1.0.0",
  "builds": {{
    "{key}": {{
      "url": "https://example.invalid/cft.zip",
      "zip_sha256": "{digest}",
      "folder": "{folder}",
      "executable": "chrome"
    }}
  }}
}}
""")
        tool(tools, "uname", f'case "$1" in -s) echo Linux;; -m) echo {machine};; esac\n')
        tool(tools, "ldconfig", "printf '%s\\n' 'libgtk-3.so.0 present' 'libasound.so.2 present' 'libnss3.so present' 'libgbm.so.1 present'\n")
        fetched = self.root / "fetched"
        # Serves the fixture for the pinned URL; anything else fails.
        tool(tools, "curl", f"""out=""; url=""
while [ $# -gt 0 ]; do case "$1" in -o) out=$2; shift 2;; --proto) shift 2;; -*) shift;; *) url=$1; shift;; esac; done
[ "$url" = https://example.invalid/cft.zip ] || exit 22
echo "$url" >> "{fetched}"
cp "{archive}" "$out"
""")
        return setup, archive, fetched

    def test_linux_x86_64_chrome_installs_its_pinned_build(self):
        setup, _, fetched = self.chrome_fixture(self.tools, "x86_64", "linux_x64", "chrome-linux64")
        tool(self.tools, "Xvfb", "exit 0\n")
        tool(self.tools, "ldconfig", "printf '%s\\n' 'libgtk-3.so.0 present' 'libasound.so.2 present' 'libgbm.so.1 present'\n")
        log = self.root / "packages"
        tool(self.tools, "id", "echo 0\n")
        tool(self.tools, "apt-get", f'echo "$*" >> "{log}"\n')
        state = self.root / "state"
        result = subprocess.run(
            ["sh", str(setup / "browser-engines.sh"), "--state-dir", str(state), "chrome"],
            env=self.env, capture_output=True, text=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertTrue((state / "plugins/cft/1.0.0/chrome-linux64/chrome").is_file())
        self.assertIn("install -y -q libnss3", log.read_text())
        self.assertEqual(fetched.read_text().count("\n"), 1)

    def test_chrome_installs_the_pinned_build_once_and_checks_its_hash(self):
        setup, archive, fetched = self.chrome_fixture(self.tools)
        tool(self.tools, "Xvfb", "exit 0\n")
        state = self.root / "state"

        def run():
            return subprocess.run(
                ["sh", str(setup / "browser-engines.sh"), "--state-dir", str(state), "chrome"],
                env=self.env, capture_output=True, text=True)
        first = run()
        self.assertEqual(first.returncode, 0, first.stderr)
        installed = state / "plugins/cft/1.0.0"
        self.assertTrue((installed / "chrome-linux-arm64/chrome").is_file())
        self.assertEqual((installed / "manifest.json").read_bytes(),
                         (setup / "src/browser/cft.json").read_bytes())
        again = run()
        self.assertEqual(again.returncode, 0, again.stderr)
        self.assertIn("already installed", again.stdout)
        self.assertEqual(fetched.read_text().count("\n"), 1, "downloaded once")

        # One whose executable is gone, which latch refuses as not
        # installed, is installed again, though its manifest is the pin.
        (installed / "chrome-linux-arm64/chrome").unlink()
        repaired = run()
        self.assertEqual(repaired.returncode, 0, repaired.stderr)
        self.assertNotIn("already installed", repaired.stdout)
        self.assertTrue((installed / "chrome-linux-arm64/chrome").is_file())
        self.assertEqual(fetched.read_text().count("\n"), 2, "downloaded again")

        # A download whose hash isn't the pin's installs nothing.
        shutil.rmtree(state)
        archive.write_bytes(b"not the pinned zip")
        bad = run()
        self.assertNotEqual(bad.returncode, 0)
        self.assertIn("nothing installed", bad.stderr)
        self.assertFalse((state / "plugins/cft/1.0.0/manifest.json").exists())

    def test_camoufox_installs_each_platform_and_refuses_an_unpinned_archive(self):
        for system, machine, key in [("Linux", "aarch64", "linux_arm64"),
                                     ("Linux", "x86_64", "linux_x64"),
                                     ("Darwin", "arm64", "mac_arm64"),
                                     ("Darwin", "x86_64", "mac_x64")]:
            with self.subTest(platform=key), tempfile.TemporaryDirectory(dir=self.root) as folder:
                root = Path(folder)
                setup = root / "setup"
                (setup / "src/browser").mkdir(parents=True)
                for name in ["browser-engines.sh", "install-packages.sh"]:
                    shutil.copyfile(ROOT / "latch" / name, setup / name)
                shutil.copytree(ROOT / "latch/camoufox", setup / "camoufox")
                archive = root / "camoufox.zip"
                executable = "camoufox-bin" if system == "Linux" else "Camoufox.app/Contents/MacOS/camoufox"
                with zipfile.ZipFile(archive, "w") as zipped:
                    zipped.writestr(executable, "pinned-camoufox-fixture")
                # A Node stand-in records npm's arguments without running packages.
                node = root / "node-fixture/bin"
                node.mkdir(parents=True)
                npm = root / "npm-called"
                tool(node, "node", f'echo "$*" > "{npm}"\nmkdir node_modules\n')
                node_archive = root / "node.tar.gz"
                with tarfile.open(node_archive, "w:gz") as tar:
                    tar.add(node.parent, arcname="node-fixture")
                build = {
                    "camoufox": {"url": "https://example.invalid/camoufox.zip",
                                  "sha256": hashlib.sha256(archive.read_bytes()).hexdigest()},
                    "node": {"url": "https://example.invalid/node.tar.gz", "folder": "node-fixture",
                             "sha256": hashlib.sha256(node_archive.read_bytes()).hexdigest()},
                }
                pin = setup / "src/browser/camoufox.json"
                pin.write_text(json.dumps({"version": "1.0-beta.1", "builds": {key: build}}, indent=2))
                tools = root / "tools"
                tools.mkdir()
                tool(tools, "uname", f'case "$1" in -s) echo {system};; -m) echo {machine};; esac\n')
                tool(tools, "ldconfig", "printf '%s\\n' 'libgtk-3.so.0 ready' 'libasound.so.2 ready' 'libX11-xcb.so.1 ready' 'libdbus-1.so.3 ready'\n")
                tool(tools, "Xvfb", "exit 0\n")
                tool(tools, "ditto", 'exec unzip -q "$3" -d "$4"\n')
                tool(tools, "curl", f"""out=""; url=""
while [ $# -gt 0 ]; do case "$1" in -o) out=$2; shift 2;; --proto) shift 2;; -*) shift;; *) url=$1; shift;; esac; done
case "$url" in
  https://example.invalid/camoufox.zip) cp "{archive}" "$out" ;;
  https://example.invalid/node.tar.gz) cp "{node_archive}" "$out" ;;
  *) exit 22 ;;
esac
""")
                packages = root / "packages"
                if key == "linux_arm64":
                    tool(tools, "ldconfig", "exit 0\n")
                    tool(tools, "id", "echo 1000\n")
                    tool(tools, "apt-cache", "exit 0\n")
                    tool(tools, "apt-get", f'echo "$*" >> "{packages}"\n')
                    tool(tools, "sudo", f'echo sudo >> "{packages}"\nexec "$@"\n')
                state = root / "state"
                env = {**os.environ, "HOME": str(root / "home"), "PATH": f"{tools}:{os.environ['PATH']}"}
                command = ["sh", str(setup / "browser-engines.sh"), "--state-dir", str(state), "camoufox"]
                first = subprocess.run(command, env=env, capture_output=True, text=True)
                self.assertEqual(first.returncode, 0, first.stderr)
                if key == "linux_arm64":
                    self.assertEqual(packages.read_text().splitlines().count("sudo"), 1)
                    self.assertIn("libgtk-3-0t64 libasound2t64 libx11-xcb1 libdbus-1-3", packages.read_text())
                installed = state / "plugins/camoufox/1.0-beta.1"
                self.assertEqual((installed / "camoufox" / executable).read_text(), "pinned-camoufox-fixture")
                self.assertEqual((installed / "camoufox/version.json").read_text(),
                                 '{"version":"1.0","build":"beta.1"}')
                self.assertEqual((installed / "manifest.json").read_bytes(), pin.read_bytes())
                self.assertIn("ci --ignore-scripts --omit=dev --no-audit --no-fund", npm.read_text())
                self.assertFalse((root / "home/.cache/camoufox").exists())
                self.assertEqual(list(installed.glob(".download.*")), [])
                again = subprocess.run(command, env=env, capture_output=True, text=True)
                self.assertEqual(again.returncode, 0, again.stderr)
                self.assertIn("already installed", again.stdout)
                shutil.rmtree(state)
                archive.write_bytes(b"not the pinned archive")
                bad = subprocess.run(command, env=env, capture_output=True, text=True)
                self.assertNotEqual(bad.returncode, 0)
                self.assertIn("not the pinned", bad.stderr)
                self.assertFalse((installed / "manifest.json").exists())
                self.assertEqual(list(installed.glob(".download.*")), [])

    def test_a_linux_install_without_bubblewrap_installs_it_as_root(self):
        setup = self.root / "setup"
        setup.mkdir()
        for name in ["install-binary.sh", "install-packages.sh"]:
            shutil.copyfile(ROOT / "latch" / name, setup / name)
        tool(setup, "latch", "echo installed-fixture\n")
        state = self.root / "state"
        seed_gog(setup, state)
        log = self.root / "root-log"
        tool(self.tools, "uname", 'case "$1" in -s) echo Linux;; -m) echo x86_64;; esac\n')
        tool(self.tools, "sudo", f'echo "sudo $*" >> "{log}"\nexec "$@"\n')
        tool(self.tools, "apt-get", f'echo "apt-get $*" >> "{log}"\n')
        link_basic_tools(self.tools)
        env = {**self.env, "PATH": str(self.tools)}
        result = subprocess.run(
            ["sh", str(setup / "install-binary.sh"), "--state-dir", str(state), "--no-browser",
             str(setup / "latch")], env=env, capture_output=True, text=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("installing as root: bubblewrap", result.stdout)
        self.assertIn("apt-get install -y -q bubblewrap", log.read_text())

    def test_chrome_set_up_after_no_browser_installs_unzip_and_xvfb_first(self):
        # A Linux x86_64 host with neither unzip nor Xvfb: only the tools named here are on
        # its PATH, and its package manager installs the two.
        tools = self.root / "linux"
        tools.mkdir()
        link_basic_tools(tools)
        unzip = shutil.which("unzip")
        self.assertIsNotNone(unzip, "the test unpacks its fixture with the real unzip")
        log = self.root / "root-log"
        tool(tools, "bwrap", "exit 0\n")
        tool(tools, "sudo", f'echo "sudo $*" >> "{log}"\nexec "$@"\n')
        tool(tools, "apt-get", f"""PATH=/usr/bin:/bin
echo "apt-get $*" >> "{log}"
[ "$1" = install ] || exit 0
for package in "$@"; do case "$package" in
  unzip) ln -sf "{unzip}" "{tools}/unzip" ;;
  xvfb) printf '#!/bin/sh\\nexit 0\\n' > "{tools}/Xvfb"; chmod 755 "{tools}/Xvfb" ;;
esac; done
""")
        setup, _, fetched = self.chrome_fixture(tools, "x86_64", "linux_x64", "chrome-linux64")
        env = {**self.env, "PATH": str(tools)}
        state = self.root / "state"

        # The installer with --no-browser installs neither.
        (setup / "src/google").mkdir(parents=True)
        shutil.copyfile(ROOT / "latch/install-binary.sh", setup / "install-binary.sh")
        tool(setup, "latch", "echo installed-fixture\n")
        seed_gog(setup, state)
        installed = subprocess.run(
            ["sh", str(setup / "install-binary.sh"), "--state-dir", str(state), "--no-browser",
             str(setup / "latch")], env=env, capture_output=True, text=True)
        self.assertEqual(installed.returncode, 0, installed.stderr)
        self.assertFalse((tools / "unzip").exists() or (tools / "Xvfb").exists())
        self.assertFalse((state / "plugins/cft").exists())

        # Later, what `latch browser setup --engine chrome` runs.
        def setup_chrome():
            return subprocess.run(
                ["sh", str(setup / "browser-engines.sh"), "--state-dir", str(state), "chrome"],
                env=env, capture_output=True, text=True)
        later = setup_chrome()
        self.assertEqual(later.returncode, 0, later.stderr)
        self.assertIn("installing as root: unzip xvfb", later.stdout)
        self.assertIn("apt-get install -y -q unzip xvfb", log.read_text())
        self.assertTrue((tools / "Xvfb").exists())
        self.assertTrue((state / "plugins/cft/1.0.0/manifest.json").is_file())
        self.assertEqual(fetched.read_text().count("\n"), 1)

        again = setup_chrome()
        self.assertEqual(again.returncode, 0, again.stderr)
        installs = [line for line in log.read_text().splitlines() if line.startswith("apt-get install")]
        self.assertEqual(len(installs), 1, "installed once")


class CallingSession(unittest.TestCase):
    def test_the_calling_sessions_latch_and_plow_settings_reach_no_install(self):
        """Run from an agent's session, with its latch state folder, plow home
        and credential set, an install still goes only where its test says."""
        parent = ROOT / ".dev/tests"
        parent.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=parent) as directory:
            real = Path(directory) / "real"
            env = {**os.environ, "LATCH_STATE_DIR": str(real / "latch"), "PLOW_HOME": str(real / "plow"),
                   "PLOW_AGENT_TOKEN": "session-credential"}
            run = subprocess.run([sys.executable, __file__,
                                  "BinaryInstall.test_no_arguments_installs_the_adjacent_binary"],
                                 env=env, capture_output=True, text=True)
            self.assertEqual(run.returncode, 0, run.stderr)
            self.assertFalse(real.exists())


if __name__ == "__main__":
    unittest.main()
