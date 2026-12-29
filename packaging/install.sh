#!/bin/sh
# Adds Neverhush to the app menu for this user account. Needs no administrator rights.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
data=${XDG_DATA_HOME:-$HOME/.local/share}
mkdir -p "$HOME/.local/bin" "$data/applications" "$data/icons/hicolor/512x512/apps"
install -m 755 "$here/neverhush" "$HOME/.local/bin/neverhush"
install -m 644 "$here/neverhush.png" "$data/icons/hicolor/512x512/apps/neverhush.png"
cat > "$data/applications/neverhush.desktop" <<DESKTOP
[Desktop Entry]
Type=Application
Name=Neverhush
Comment=Music player with Permaplay
Comment[de]=Musikplayer mit Permaplay
Comment[es]=Reproductor de música con Permaplay
Comment[fr]=Lecteur de musique avec Permaplay
Exec="$HOME/.local/bin/neverhush"
Icon=neverhush
Categories=AudioVideo;Audio;Player;
DESKTOP
echo "Done. Neverhush is now in your app menu."
