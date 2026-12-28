"""Check latch's copy of Apple's shared-credentials list against COMMIT.

    python3 scripts/shared-credentials-pin.py

Rewrites `src/vault/password-manager-resources/` where it differs, and then
exits 1. To take a newer list, change COMMIT first. Groups Apple doesn't
list go in `src/vault/shared-credentials-extra.json`.
"""

import sys
import urllib.request
from pathlib import Path

COMMIT = "c82a0d0e1cc137568ba49e79a214a936c3d5bcb3"
URL = f"https://raw.githubusercontent.com/apple/password-manager-resources/{COMMIT}"
COPY = Path(__file__).parent.parent / "src/vault/password-manager-resources"

changed = []
for path in ["quirks/shared-credentials.json", "LICENSE.md"]:
    upstream = urllib.request.urlopen(f"{URL}/{path}", timeout=30).read()
    copy = COPY / Path(path).name
    if copy.read_bytes() != upstream:
        copy.write_bytes(upstream)
        changed.append(copy.name)
sys.exit(f"rewrote {', '.join(changed)}" if changed else 0)
