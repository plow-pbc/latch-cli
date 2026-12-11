# dmgbuild's settings for the release's disk image: the app beside a link to
# /Applications, over an arrow from one to the other, in the 540x420 window
# with 80-point icons the Electron app's disk image had. dmgbuild runs this
# with `defines` from its -D options:
#   dmgbuild -s latch/macos/dmg-settings.py -D app=<Plow Latch.app> \
#     -D background=latch/macos/dmg-background.tiff <volume name> <out.dmg>
# dmg-background.tiff holds the 540x420 picture and its 1080x840 @2x.
import os.path

app = defines["app"]  # noqa: F821 (dmgbuild's)
name = os.path.basename(app)

format = "ULFO"
files = [app]
symlinks = {"Applications": "/Applications"}
icon = os.path.join(app, "Contents", "Resources", "AppIcon.icns")
background = defines["background"]  # noqa: F821

window_rect = ((400, 100), (540, 420))
default_view = "icon-view"
icon_size = 80
text_size = 12
icon_locations = {name: (140, 180), "Applications": (400, 180)}
