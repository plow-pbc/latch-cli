"""Checks a release disk image built with latch/macos/dmg-settings.py: lzfse
compressed (ULFO), holding only the app and a link to /Applications, and
laid out as the settings ask in the Finder window its .DS_Store describes.
Prints that layout. Needs dmgbuild's ds_store and mac_alias
(latch/macos/dmg-requirements.txt).
    check-dmg.py DMG APP_NAME
"""

import os
import plistlib
import subprocess
import sys
import tempfile

from ds_store import DSStore
from mac_alias import Alias


def check(dmg, app):
    info = plistlib.loads(subprocess.check_output(["hdiutil", "imageinfo", "-plist", dmg]))
    assert info["Format"] == "ULFO", info["Format"]
    with tempfile.TemporaryDirectory() as mounts:
        attached = plistlib.loads(subprocess.check_output(
            ["hdiutil", "attach", "-readonly", "-nobrowse", "-noautoopen", "-mountrandom", mounts, "-plist", dmg]))
        volume = next(e["mount-point"] for e in attached["system-entities"] if "mount-point" in e)
        try:
            check_volume(volume, app)
        finally:
            subprocess.run(["hdiutil", "detach", volume], check=True, stdout=subprocess.DEVNULL)


def check_volume(volume, app):
    shown = sorted(n for n in os.listdir(volume) if not n.startswith("."))
    assert shown == ["Applications", app], shown
    assert os.readlink(os.path.join(volume, "Applications")) == "/Applications"
    assert os.path.isfile(os.path.join(volume, app, "Contents", "Info.plist"))
    assert os.path.isfile(os.path.join(volume, ".VolumeIcon.icns"))
    with DSStore.open(os.path.join(volume, ".DS_Store"), "r") as store:
        window = store["."]["bwsp"]
        view = store["."]["icvp"]
        places = {name: store[name]["Iloc"] for name in shown}
    background = Alias.from_bytes(view["backgroundImageAlias"]).target.filename
    layout = {
        "window": window["WindowBounds"],
        "icon size": view["iconSize"],
        "text size": view["textSize"],
        "icons": places,
        "background": background,
    }
    print(layout)
    assert window["WindowBounds"] == "{{400, 100}, {540, 420}}", window
    assert view["iconSize"] == 80 and view["textSize"] == 12, view
    assert view["backgroundType"] == 2, view
    assert places == {app: (140, 180), "Applications": (400, 180)}, places
    assert os.path.isfile(os.path.join(volume, background)), background


if __name__ == "__main__":
    if len(sys.argv) != 3:
        sys.exit("usage: check-dmg.py DMG APP_NAME")
    check(sys.argv[1], sys.argv[2] + ".app")
