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
                    signed_by_plow=True, args=(TAG, "--bin-dir", "tools bin")):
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
            (fakes / "curl").write_text(f'''#!/bin/sh
out=""
url=""
while [ "$#" -gt 0 ]; do
  case "$1" in
    -o | --proto) [ "$1" = -o ] && out=$2; shift 2 ;;
    -*) shift ;;
    *) url=$1; shift ;;
  esac
done
case "$url" in
  https://releases.plow.co/latch-cli/releases/{TAG}/*) cp "{served}/${{url##*/}}" "$out" ;;
  *) exit 22 ;;
esac
''')
            (fakes / "uname").write_text(
                f'#!/bin/sh\ncase "$1" in -s) echo {SYSTEM};; -m) echo {machine};; esac\n')
            # codesign and Gatekeeper, as they judge the fixture's plow.
            for tool in ["codesign", "spctl"]:
                (fakes / tool).write_text(f"#!/bin/sh\nexit {0 if signed_by_plow else 1}\n")
            for tool in fakes.iterdir():
                tool.chmod(0o755)
            caller = root / "caller"
            caller.mkdir()
            result = subprocess.run(
                ["sh", str(installer), *args], cwd=caller, capture_output=True, text=True,
                env={**os.environ, "PATH": f"{fakes}:{os.environ['PATH']}", "HOME": str(root)},
            )
            installed = caller / "tools bin/plow"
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
        for args in [(), ("v0.1.0-183",), (TAG, "--bin-dir"), (TAG, "--state-dir", "x")]:
            with self.subTest(args=args):
                self.assertNotEqual(self.install(args=args).returncode, 0)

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
