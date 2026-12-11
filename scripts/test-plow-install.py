"""plow's install.sh against a release served from a local folder and signed
with a key made for the tests: what installs, and what never does.

A Mac checks the signature with the release's own plow (PLOW_RELEASE_PLOW,
the one just built), Linux with openssl, so each runs the tests of its own
targets."""
import fcntl
import hashlib
import importlib.util
import io
import os
from pathlib import Path
import re
import subprocess
import tarfile
import tempfile
import termios
import unittest

ROOT = Path(__file__).resolve().parents[1]
INSTALLER = ROOT / "latch/plow-cli/install.sh"
# The minisign signer of latch's installer tests.
spec = importlib.util.spec_from_file_location("release", ROOT / "scripts/test-install-release.py")
release = importlib.util.module_from_spec(spec)
spec.loader.exec_module(release)
SYSTEM, TARGETS, RELEASE, OTHER = release.SYSTEM, release.TARGETS, release.RELEASE, release.OTHER
TAG = "plow-v0.1.0-7"
# The release's plow: as `setup`, it says the line it read and which plow
# PATH finds; anything else is
# the real plow a Mac checks signatures with, or on Linux a stand-in.
PLOW = """#!/bin/sh
case "${1:-}" in
  setup) read -r line; echo "setup read: $line"; echo "plow on PATH: $(command -v plow)" ;;
  *) %s ;;
esac
"""


class PlowInstall(unittest.TestCase):
    def run_install(self, machine, target, key=RELEASE, comment=f"plow {TAG}", corrupt=False,
                    signed_by_plow=True, args=(TAG, "--bin-dir", "tools bin"), latest=None, staging=None,
                    shell="/bin/sh", profiles=(), on_path=False, typed=None, env=None):
        """LATEST, when given, is the (tag, key, comment) plow/latest.json is
        served with, its signature in the release's folder. STAGING, when
        given, is a file another run is writing in the bin folder. The run is
        SHELL's user's, whose home holds PROFILES (name, text) first, with the
        bin folder ON_PATH or not; the result's `profiles` is each profile in
        the home after it. With TYPED, the run has a terminal, where TYPED
        is typed; without, none. ENV is added to its environment, which
        has no CI unless ENV names one."""
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            served = root / "served"
            served.mkdir()
            fakes = root / "fakes"
            fakes.mkdir()
            installer = root / "install.sh"
            installer.write_text(re.sub(r"(?m)^release_key=.*$", f"release_key={RELEASE.public}",
                                        INSTALLER.read_text()))
            archive = served / f"{TAG}-{target}.tar.gz"
            with tarfile.open(archive, "w:gz") as tar:
                plow = tarfile.TarInfo(f"{TAG}-{target}/plow")
                other = (f"exec '{os.environ['PLOW_RELEASE_PLOW']}' \"$@\"" if SYSTEM == "Darwin"
                         else """echo '{"version":"plow fixture"}'""")
                body = (PLOW % other).encode()
                plow.size, plow.mode = len(body), 0o755
                tar.addfile(plow, io.BytesIO(body))
            digest = "0" * 64 if corrupt else hashlib.sha256(archive.read_bytes()).hexdigest()
            sums = f"{digest}  {archive.name}\n".encode()
            (served / "SHA256SUMS").write_bytes(sums)
            (served / "SHA256SUMS.minisig").write_text(key.sign(sums, comment))
            if latest:
                named, latest_key, latest_comment = latest
                body = f'{{"tag":"{named}"}}\n'.encode()
                (served / "latest.json").write_bytes(body)
                (served / "latest.json.minisig").write_text(latest_key.sign(body, latest_comment))
            release.fake_tools(fakes, [f"latch-cli/releases/{TAG}/", "latch-cli/plow/"], machine,
                               signed_by_plow)
            caller = root / "caller"
            caller.mkdir()
            for name, text in profiles:
                (root / name).write_text(text)
            bin_dir = args[args.index("--bin-dir") + 1] if "--bin-dir" in args[:-1] else None
            install_dir = caller.resolve() / bin_dir if bin_dir else root.resolve() / ".local/bin"
            if staging:
                (install_dir / staging).mkdir(parents=True)
            # `curl | sh` gives the script no input of its own. A new session
            # has no terminal until it opens one, made its controlling terminal.
            # It does not echo: a Mac's last close of a terminal waits for
            # output no one here reads.
            terminal = os.openpty() if typed is not None else None
            if terminal:
                attrs = termios.tcgetattr(terminal[1])
                attrs[3] &= ~termios.ECHO
                termios.tcsetattr(terminal[1], termios.TCSANOW, attrs)
                os.write(terminal[0], typed)
            def session():
                if terminal:
                    fcntl.ioctl(terminal[1], termios.TIOCSCTTY, 0)
            try:
                result = subprocess.run(
                    ["sh", str(installer), *args], cwd=caller, capture_output=True, text=True,
                    stdin=subprocess.DEVNULL, start_new_session=True, preexec_fn=session,
                    pass_fds=terminal[1:] if terminal else (),
                    env={**{k: v for k, v in os.environ.items() if k not in ("ZDOTDIR", "CI")},
                         "SHELL": shell,
                         "PATH": ":".join([str(fakes), *[str(install_dir)] * on_path, os.environ["PATH"]]),
                         "HOME": str(root.resolve()), "FIXTURE": str(served), **(env or {})},
                )
            finally:
                for fd in terminal or ():
                    os.close(fd)
            result.profiles = {path.name: path.read_text() for path in root.glob(".*")
                               if path.is_file()}
            installed = result.installed = install_dir / "plow"
            if result.returncode == 0:
                self.assertTrue(os.access(installed, os.X_OK))
                self.assertIn('"version"', result.stdout)
                # On a Mac, setup ran or its command was printed.
                started = "setup read: " in result.stdout
                printed = f"\n  Next, set up your agent at a terminal:\n\n    '{installed}' setup\n"
                self.assertEqual(started or printed in result.stdout, SYSTEM == "Darwin")
            else:
                self.assertFalse(installed.exists(), "plow was installed from a release that failed its checks")
            return result

    def install(self, **options):
        return self.run_install(*TARGETS[0], **options)

    def assertRefused(self, result, why):
        self.assertNotEqual(result.returncode, 0, result.stdout)
        self.assertIn(why, result.stderr)

    def test_every_target_installs_into_the_folder_named(self):
        for machine, target in TARGETS:
            with self.subTest(target=target):
                result = self.run_install(machine, target)
                self.assertEqual(result.returncode, 0, result.stderr)

    def test_a_release_or_latest_json_signed_for_anything_else_never_installs(self):
        for key, comment in [(OTHER, f"plow {TAG}"), (RELEASE, f"latch {TAG}"),
                             (RELEASE, "plow plow-v0.1.0-6"), (RELEASE, "latch v0.1.0-183")]:
            for file, options in [("SHA256SUMS", dict(key=key, comment=comment)),
                                  ("latest.json", dict(args=("--bin-dir", "tools bin"),
                                                       latest=(TAG, key, comment)))]:
                with self.subTest(file=file, comment=comment, other_key=key is OTHER):
                    self.assertRefused(self.install(**options),
                                       f"{file} is not signed with the release key for plow {TAG}")

    def test_an_archive_sha256sums_does_not_list_never_installs(self):
        self.assertRefused(self.install(corrupt=True), "computed checksum did NOT match")

    def test_only_a_release_tag_names_a_release(self):
        for args in [("v0.1.0-183",), (TAG, "--bin-dir"), (TAG, "--state-dir", "x"),
                     ("--bin-dir",), ("--state-dir", "x")]:
            with self.subTest(args=args):
                self.assertNotEqual(self.install(args=args).returncode, 0)

    def test_with_no_tag_the_release_latest_json_names_installs(self):
        for args in [("--bin-dir", "tools bin"), ("latest", "--bin-dir", "tools bin")]:
            with self.subTest(args=args):
                result = self.install(args=args, latest=(TAG, RELEASE, f"plow {TAG}"))
                self.assertEqual(result.returncode, 0, result.stderr)

    def test_with_no_tag_and_no_latest_json_nothing_installs(self):
        self.assertRefused(self.install(args=("--bin-dir", "tools bin")),
                           "could not download plow/latest.json")

    def test_a_latest_json_naming_anything_but_a_plow_release_never_installs(self):
        # The last is two "tag" lines, the first of them a good tag.
        for named in ["v0.1.0-183", "plow-v0.1.0-7/../x", "", f'{TAG}"}}\n{{"tag":"x[1-2]']:
            with self.subTest(named=named):
                result = self.install(args=("--bin-dir", "tools bin"),
                                      latest=(named, RELEASE, f"plow {named}"))
                self.assertRefused(result, "expected a plow release tag")

    def test_a_run_never_writes_through_another_runs_staging_file(self):
        result = self.install(staging=".plow.new")
        self.assertEqual(result.returncode, 0, result.stderr)

    # Only on a Mac does a release's plow carry Plow's signature.
    if SYSTEM == "Darwin":
        def test_a_plow_plow_did_not_sign_never_runs(self):
            self.assertRefused(self.install(signed_by_plow=False), "is not one Plow signed")

    def test_the_bin_folder_goes_on_path_in_the_shells_profiles_once(self):
        export = 'export PATH="$HOME/caller/tools bin:$PATH"'
        plows, latchs = f"{export}  # added by plow's installer\n", f"{export}  # added by latch's installer"
        # A Mac's terminals are login shells; Linux's read ~/.zshrc.
        zsh = [".zprofile", *[".zshrc"] * (SYSTEM == "Linux")]
        for shell, before, on_path, after, said in [
            ("/bin/zsh", (), False, dict.fromkeys(zsh, plows), f"open a new terminal, or run: {export}"),
            # A rerun, and a line commented out, which puts nothing on PATH.
            ("/bin/zsh", [(".zprofile", plows), (".zshrc", plows)], False,
             {".zprofile": plows, ".zshrc": plows}, export),
            ("/bin/zsh", [(".zprofile", f"# {export}")], False,
             {**dict.fromkeys(zsh, plows), ".zprofile": f"# {export}\n{plows}"}, export),
            # This terminal's PATH may be an export of its own: no hint, but the profile.
            ("/bin/zsh", (), True, dict.fromkeys(zsh, plows), None),
            ("/bin/bash", [(".bash_profile", latchs)], False,
             {".bash_profile": latchs, ".bashrc": plows}, export),
            ("/bin/fish", (), False, {}, f"to your shell's PATH to run plow by name: {export}"),
        ]:
            with self.subTest(shell=shell, before=before, on_path=on_path):
                result = self.install(shell=shell, profiles=before, on_path=on_path)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(result.profiles, after)
                if said:
                    self.assertIn(said, result.stdout)
                else:
                    self.assertNotIn("this terminal", result.stdout)

    def test_a_bin_folders_name_is_printed_as_the_profile_has_it_or_not_at_all(self):
        # The hint keeps the profile's backslashes, which dash's echo would not.
        result = self.install(shell="/bin/zsh", args=(TAG, "--bin-dir", "back\\slash"))
        self.assertIn('run: export PATH="$HOME/caller/back\\\\slash:$PATH"\n', result.stdout)
        # PATH can't hold a folder with a colon: nothing names it there.
        result = self.install(shell="/bin/zsh", args=(TAG, "--bin-dir", "a b:c"))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn(f"which holds a colon: run plow as '{result.installed}'\n", result.stdout)
        self.assertEqual(result.profiles, {})

    def test_on_a_mac_setup_starts_at_the_terminal_by_the_path_installed(self):
        # The bin folder is not on PATH, and the script's own input is not the terminal.
        result = self.install(typed=b"Robin\n")
        self.assertEqual(result.returncode, 0, result.stderr)
        said = f"setup read: Robin\nplow on PATH: {result.installed}\n"
        self.assertEqual(said in result.stdout, SYSTEM == "Darwin")
        self.assertNotIn("Next, set up your agent", result.stdout)

    def test_with_no_terminal_in_ci_or_with_no_setup_setup_is_only_named(self):
        for options in [dict(), dict(typed=b"Robin\n", env={"CI": "true"}),
                        dict(typed=b"Robin\n", args=("--no-setup", TAG, "--bin-dir", "tools bin")),
                        dict(typed=b"Robin\n", args=(TAG, "--bin-dir", "tools bin", "--no-setup")),
                        # Setup's PATH would split a folder with a colon in two.
                        dict(typed=b"Robin\n", args=(TAG, "--bin-dir", "a b:c"))]:
            with self.subTest(**{k: v for k, v in options.items() if k != "typed"}):
                result = self.install(**options)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertNotIn("setup read", result.stdout)
                self.assertEqual(f"    '{result.installed}' setup\n" in result.stdout, SYSTEM == "Darwin")

    def test_install_sh_carries_the_key_latch_update_checks(self):
        update = (ROOT / "latch/src/update.rs").read_text()
        key = re.search(r'const RELEASE_KEY: &str = "([^"]+)"', update).group(1)
        self.assertIn(f"\nrelease_key={key}\n", INSTALLER.read_text())


if __name__ == "__main__":
    unittest.main()
