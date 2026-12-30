#!/bin/bash
# Describes an installer for the updater and signs that: sign.sh <version> <secret key> <installer> <target folder>
set -euo pipefail
printf '{"version":"%s","size":%s,"sha256":"%s"}' "$1" "$(stat -c %s "$3")" "$(sha256sum "$3" | cut -c1-64)" > "$4/update.json"
openssl pkeyutl -sign -rawin -inkey "$2" -in "$4/update.json" -out "$4/update.sig"
