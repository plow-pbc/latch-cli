"""Run the test installer with only its pinned browser builds shared."""
import fcntl
import hashlib
import os
from pathlib import Path
import platform
import sys


def cache():
    return Path.home() / ".cache/latch/test-engines"


def install(command):
    state = Path(command[command.index("--state-dir") + 1])
    plugins = state / "plugins"
    plugins.mkdir(parents=True, exist_ok=True)
    root = cache() / f"{platform.system()}-{platform.machine()}"
    root.mkdir(mode=0o700, parents=True, exist_ok=True)
    # Keep the lock across exec, including if the test runner is interrupted.
    with (root / "install.lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        os.set_inheritable(lock.fileno(), True)
        for engine in ("cft", "camoufox"):
            # A helper or recipe can change without a browser version bump.
            pin = Path("src/browser", engine + ".json").read_bytes()
            target = root / engine / hashlib.sha256(pin).hexdigest()
            target.mkdir(parents=True, exist_ok=True)
            link = plugins / engine
            if link.is_symlink() and link.readlink() != target:
                link.unlink()
            if not link.is_symlink():
                link.symlink_to(target)
        os.execvp(command[0], command)


if __name__ == "__main__":
    install(sys.argv[1:])
