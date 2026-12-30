#!/bin/bash
# Turns the unpacked Linux folder into a package for Ubuntu and Debian: deb.sh <folder> <version> <target file>
set -euo pipefail
root=$(mktemp -d); chmod 755 "$root"
install -Dm755 "$1/neverhush" "$root/usr/bin/neverhush"
install -Dm644 "$1/neverhush.png" "$root/usr/share/icons/hicolor/512x512/apps/neverhush.png"
for f in README.txt PRIVACY.txt LICENSE.txt LICENSES.txt; do install -Dm644 "$1/$f" "$root/usr/share/doc/neverhush/$f"; done
mkdir -p "$root/usr/share/applications" "$root/DEBIAN"
# The same menu entry as in install.sh.
sed -n '/^\[Desktop Entry\]/,/^DESKTOP$/p' "$1/install.sh" | sed '$d; s|^Exec=.*|Exec=neverhush|' > "$root/usr/share/applications/neverhush.desktop"
# What the program links to comes from the program itself. The rest is only loaded when the window opens.
work=$(mktemp -d); mkdir "$work/debian"; printf 'Source: neverhush\n\nPackage: neverhush\nArchitecture: amd64\n' > "$work/debian/control"
linked=$(cd "$work" && dpkg-shlibdeps -O -e"$root/usr/bin/neverhush" 2>/dev/null | sed 's/^shlibs:Depends=//')
cat > "$root/DEBIAN/control" <<CONTROL
Package: neverhush
Version: $2
Architecture: amd64
Section: sound
Priority: optional
Maintainer: Neverhush <53747224+Brain2k-0005@users.noreply.github.com>
Homepage: https://neverhush.com
Installed-Size: $(du -sk "$root/usr" | cut -f1)
Depends: $linked, libx11-6, libx11-xcb1, libxcursor1, libxi6, libxkbcommon0, libxkbcommon-x11-0, libwayland-client0, xdg-utils
Recommends: pulseaudio-utils, zenity | kdialog
Description: Lightweight music player with Permaplay for Spotify Premium
 Neverhush plays through your Spotify Premium account and keeps the music going.
 A private project, not affiliated with Spotify. Test version.
CONTROL
dpkg-deb --root-owner-group --build "$root" "$3"
