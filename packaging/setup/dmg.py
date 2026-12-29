"""Layout of the Mac disk image, read by dmgbuild. The app comes in as a define."""
files = [defines["app"]]  # noqa: F821
symlinks = {"Applications": "/Applications"}
icon = defines["app"] + "/Contents/Resources/app.icns"  # noqa: F821
background = "packaging/setup/background.png"
window_rect = ((200, 160), (640, 440))
icon_locations = {"Neverhush.app": (170, 160), "Applications": (470, 160)}
icon_size = 112
text_size = 13
default_view = "icon-view"
format = "UDZO"
