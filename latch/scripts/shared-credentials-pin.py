"""Check latch's copy of Apple's shared-credentials list against COMMIT.

    python3 scripts/shared-credentials-pin.py

Rewrites `src/vault/shared-credentials.json` and `LICENSE-Apple` where they
differ, and then exits 1. To take a newer list, change COMMIT first. Groups Apple doesn't
list go in `src/vault/shared-credentials-extra.json`.
"""

import sys
import urllib.request
from pathlib import Path

COMMIT = "c82a0d0e1cc137568ba49e79a214a936c3d5bcb3"
URL = f"https://raw.githubusercontent.com/apple/password-manager-resources/{COMMIT}"
LATCH = Path(__file__).parent.parent

changed = []
for path, copy in [
    ("quirks/shared-credentials.json", LATCH / "src/vault/shared-credentials.json"),
    ("LICENSE.md", LATCH / "LICENSE-Apple"),
]:
    upstream = urllib.request.urlopen(f"{URL}/{path}", timeout=30).read()
    if copy.read_bytes() != upstream:
        copy.write_bytes(upstream)
        changed.append(copy.name)
sys.exit(f"rewrote {', '.join(changed)}" if changed else 0)
