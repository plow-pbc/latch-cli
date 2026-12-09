"""plow's install.sh against a release served from a local folder and signed
with a key made for the tests: what installs, and what never does.

A Mac checks the signature with the release's own plow (PLOW_RELEASE_PLOW,
the one just built), Linux with openssl, so each runs the tests of its own
targets."""
import hashlib
import importlib.util
import io
import os
from pathlib import Path
import re
import subprocess
import tarfile
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
INSTALLER = ROOT / "latch/plow-cli/install.sh"
# The minisign signer of latch's installer tests.
spec = importlib.util.spec_from_file_location("release", ROOT / "scripts/test-install-release.py")
release = importlib.util.module_from_spec(spec)
spec.loader.exec_module(release)
SYSTEM, TARGETS, RELEASE, OTHER = release.SYSTEM, release.TARGETS, release.RELEASE, release.OTHER
TAG = "plow-v0.1.0-7"


class PlowInstall(unittest.TestCase):
    def run_install(self, machine, target, key=RELEASE, comment=f"plow {TAG}", corrupt=False,
                    signed_by_plow=True, args=(TAG, "--bin-dir", "tools bin"), latest=None, runs=1):
        """LATEST, when given, is the (tag, key, comment) plow/latest.json is
        served with. RUNS installs that many times into the same folder."""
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
                if SYSTEM == "Darwin":
                    plow.type, plow.linkname = tarfile.SYMTYPE, os.environ["PLOW_RELEASE_PLOW"]
                    tar.addfile(plow)
                else:
                    body = b'#!/bin/sh\necho \'{"version":"plow fixture"}\'\n'
                    plow.size, plow.mode = len(body), 0o755
                    tar.addfile(plow, io.BytesIO(body))
            digest = "0" * 64 if corrupt else hashlib.sha256(archive.read_bytes()).hexdigest()
            sums = f"{digest}  {archive.name}\n".encode()
            (served / "SHA256SUMS").write_bytes(sums)
            (served / "SHA256SUMS.minisig").write_text(key.sign(sums, comment))
            if latest:
                named, latest_key, latest_comment = latest
                body = f'{{"tag":"{named}","build":7}}\n'.encode()
                (served / "latest.json").write_bytes(body)
                (served / "latest.json.minisig").write_text(latest_key.sign(body, latest_comment))
            release.fake_tools(fakes, [f"latch-cli/releases/{TAG}/", "latch-cli/plow/"], machine,
                               signed_by_plow)
            caller = root / "caller"
            caller.mkdir()
            installed = caller / "tools bin/plow"
            self.installs = []
            for _ in range(runs):
                result = subprocess.run(
                    ["sh", str(installer), *args], cwd=caller, capture_output=True, text=True,
                    env={**os.environ, "PATH": f"{fakes}:{os.environ['PATH']}", "HOME": str(root),
                         "FIXTURE": str(served)},
                )
                if installed.exists():
                    self.installs.append(os.stat(installed).st_ino)
            if result.returncode == 0:
                self.assertTrue(os.access(installed, os.X_OK))
                self.assertIn('"version"', result.stdout)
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

    def test_a_release_signed_for_anything_else_never_installs(self):
        for key, comment in [(OTHER, f"plow {TAG}"), (RELEASE, f"latch {TAG}"),
                             (RELEASE, "plow plow-v0.1.0-6"), (RELEASE, "latch v0.1.0-183")]:
            with self.subTest(comment=comment, other_key=key is OTHER):
                result = self.install(key=key, comment=comment)
                self.assertRefused(result, f"SHA256SUMS is not signed with the release key for plow {TAG}")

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

    def test_a_latest_json_signed_for_anything_else_never_installs(self):
        for key, comment in [(OTHER, f"plow {TAG}"), (RELEASE, f"latch {TAG}"),
                             (RELEASE, "plow plow-v0.1.0-6"), (RELEASE, "latch v0.1.0-183")]:
            with self.subTest(comment=comment, other_key=key is OTHER):
                result = self.install(args=("--bin-dir", "tools bin"), latest=(TAG, key, comment))
                self.assertRefused(result, f"latest.json is not signed with the release key for plow {TAG}")

    def test_a_latest_json_naming_anything_but_a_plow_release_never_installs(self):
        for named in ["v0.1.0-183", "plow-v0.1.0-7/../x", ""]:
            with self.subTest(named=named):
                result = self.install(args=("--bin-dir", "tools bin"),
                                      latest=(named, RELEASE, f"plow {named}"))
                self.assertRefused(result, "expected a plow release tag")

    def test_installing_the_plow_already_there_leaves_it_in_place(self):
        result = self.install(runs=2)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(len(self.installs), 2)
        self.assertEqual(self.installs[0], self.installs[1])

    # Only on a Mac does a release's plow carry Plow's signature.
    if SYSTEM == "Darwin":
        def test_a_plow_plow_did_not_sign_never_runs(self):
            self.assertRefused(self.install(signed_by_plow=False), "is not one Plow signed")

    def test_install_sh_carries_the_key_latch_update_checks(self):
        update = (ROOT / "latch/src/update.rs").read_text()
        key = re.search(r'const RELEASE_KEY: &str = "([^"]+)"', update).group(1)
        self.assertIn(f"\nrelease_key={key}\n", INSTALLER.read_text())


if __name__ == "__main__":
    unittest.main()
