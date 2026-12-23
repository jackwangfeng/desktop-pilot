# Finder icon centers in points, shared with background.swift.
app = defines["app"]
format = "UDZO"
files = [app]
symlinks = {"Applications": "/Applications"}
# Avoid writing FinderInfo onto the signed bundle (strict codesign verification).
icon = app + "/Contents/Resources/AppIcon.icns"
window_rect = ((160, 140), (660, 400))
icon_locations = {"DesktopPilot.app": (166, 198), "Applications": (494, 198)}
background = defines["background"]
icon_size = 112
text_size = 14
default_view = "icon-view"
show_toolbar = False
show_sidebar = False
show_status_bar = False
show_tab_view = False
