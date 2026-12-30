#!/bin/bash
# Describes an installer for the updater and signs that: sign.sh <version> <secret key> <installer> <target folder>
# The last changes go along, so that the app can show them before installing.
set -euo pipefail
python - "$1" "$3" "$4/update.json" <<'P'
import hashlib, json, pathlib, sys
version, setup, target = sys.argv[1:]
data = pathlib.Path(setup).read_bytes()
offer = {"version": version, "size": len(data), "sha256": hashlib.sha256(data).hexdigest()}
offer["changes"] = json.loads(pathlib.Path("changelog.json").read_text("utf-8"))[:5]
pack = lambda: json.dumps(offer, ensure_ascii=False, separators=(",", ":")).encode()
# Up to 0.2.5, Neverhush reads no more than 10,000 bytes here.
while len(pack()) > 9000: offer["changes"].pop()
pathlib.Path(target).write_bytes(pack())
P
openssl pkeyutl -sign -rawin -inkey "$2" -in "$4/update.json" -out "$4/update.sig"
