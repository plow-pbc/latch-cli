"""Check latch's copy of Apple's shared-credentials list against COMMIT.

    python3 scripts/shared-credentials-pin.py

Rewrites `src/vault/shared-credentials.json` and `LICENSE-Apple` where they
differ, and then exits 1. To take a newer list, change COMMIT first.

A group Apple doesn't list goes in `src/vault/shared-credentials-extra.json`
only when the company itself, or Bitwarden's equivalent domains
(`StaticStore.cs`), shows one sign-in serves all of it:
- Google, Apple, Microsoft, Comcast, DocuSign, Atlassian: within Bitwarden's;
- Expedia: accounts.expediagroup.com/.well-known/webauthn names all four;
- Hostex: hostex.io's own sign-in link goes to app.hostex.ai.
"""

import json
import sys
import urllib.request
from pathlib import Path

COMMIT = "c82a0d0e1cc137568ba49e79a214a936c3d5bcb3"
URL = f"https://raw.githubusercontent.com/apple/password-manager-resources/{COMMIT}"
LATCH = Path(__file__).parent.parent

# GitHub serves a fork's unmerged commits, and branches, under Apple's name too.
MAIN = f"https://api.github.com/repos/apple/password-manager-resources/compare/{COMMIT}...main"
base = json.load(urllib.request.urlopen(MAIN, timeout=30))["merge_base_commit"]["sha"]
if base != COMMIT:
    sys.exit(f"{COMMIT} is not a commit on Apple's main")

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
