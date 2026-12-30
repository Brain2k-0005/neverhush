#!/bin/bash
# Publishes the website and the packages: publish.sh <version>, for example 0.2.0.
# Without a version only the website is updated, the downloads stay.
# The secret key for updates is only on the developer's computer: without it, or with a copy of this repository,
# nobody can sign anything that Neverhush would install by itself.
# Needs GH_TOKEN and the finished packages in downloads/. Website and downloads live in their own repository.
set -euo pipefail
cd "$(dirname "$0")/.."
repo=Brain2k-0005/neverhush-download; load="https://github.com/$repo/releases/latest/download"
site=https://neverhush.com
key=${NEVERHUSH_KEY:-$HOME/.neverhush-release/update-key.pem}
packs=(Neverhush-Setup.exe Neverhush-Mac.dmg Neverhush-Linux.deb Neverhush-Linux.tar.gz)
if [ -n "${1:-}" ]; then
  grep -qF "\"version\": \"$1\"" changelog.json || { echo "$1 is missing in changelog.json"; exit 1; }
  # What Neverhush asks for when it looks for updates.
  bash packaging/sign.sh "$1" "$key" downloads/Neverhush-Setup.exe downloads
  own=$(openssl pkey -in "$key" -pubout -outform DER | tail -c 32 | xxd -p -c 32)
  grep -q "$own" src/update.rs || { echo "this key doesn't belong to the program"; exit 1; }
  packs+=(update.json update.sig)
fi
dir=$(mktemp -d); trap 'rm -rf "$dir"' EXIT
login() { git -C "$dir" -c credential.helper= -c credential.helper='!f(){ echo username=Brain2k-0005; echo "password=$GH_TOKEN"; };f' "$@"; }
login clone -q "https://github.com/$repo.git" . 2>/dev/null
find "$dir" -mindepth 1 -maxdepth 1 ! -name .git -exec rm -rf {} +
python packaging/site.py "$dir" "$load" "$site"; touch "$dir/.nojekyll"; echo "${site#https://}" > "$dir/CNAME"
printf '# Neverhush\n\nA lightweight music player for your Spotify Premium account, for Windows, Mac and Linux. Test version.\n\n**[Website with guide and downloads](%s/)** in English, Deutsch, Español and Français.\n\nThe source code is at [Brain2k-0005/neverhush](https://github.com/Brain2k-0005/neverhush).\n\nNeverhush is a private project. It is not affiliated with or endorsed by Spotify.\n' "$site" > "$dir/README.md"
git -C "$dir" config user.name Brain2k-0005
git -C "$dir" config user.email 53747224+Brain2k-0005@users.noreply.github.com
git -C "$dir" add -A
git -C "$dir" diff --cached --quiet || git -C "$dir" commit -qm "Neverhush ${1:-website}"
login push -q origin HEAD:main
[ -n "${1:-}" ] || exit 0
sums=$(cd downloads && sha256sum "${packs[@]}")
note=$(printf 'Test version. Guide: %s/\n\nSource code (GPL-3.0): https://github.com/Brain2k-0005/neverhush\n\nChecksums (SHA-256):\n```\n%s\n```\n' "$site" "$sums")
if gh release view "v$1" -R $repo >/dev/null 2>&1; then
  gh release upload "v$1" -R $repo --clobber "${packs[@]/#/downloads/}"; gh release edit "v$1" -R $repo --notes "$note" >/dev/null
else
  gh release create "v$1" -R $repo --target main --title "Neverhush $1" --notes "$note" "${packs[@]/#/downloads/}"
fi
