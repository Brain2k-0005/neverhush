"""Writes the licenses of all included components to a file: python packaging/licenses.py <target> <platform>"""
import json, pathlib, subprocess, sys

target, platform = sys.argv[1:3]
raw = subprocess.run(["cargo", "metadata", "--format-version", "1", "--locked", "--filter-platform", platform],
                     capture_output=True, check=True).stdout
meta = json.loads(raw)
packages = {p["id"]: p for p in meta["packages"]}
nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
seen, todo = set(), [meta["resolve"]["root"]]
while todo:
    one = todo.pop()
    if one not in seen:
        seen.add(one)
        todo += [d["pkg"] for d in nodes[one]["deps"] if any(k["kind"] is None for k in d["dep_kinds"])]
seen.discard(meta["resolve"]["root"])

STARTS = ("LICEN", "COPYING", "NOTICE", "COPYRIGHT", "UNLICENSE")
texts, out = {}, ["Neverhush includes these components made by other people. Thank you!\n",
                  "Neverhush itself and Slint (https://slint.dev) are used under the GNU GPL 3.0, see LICENSE.txt.\n"]
for p in sorted((packages[i] for i in seen), key=lambda p: p["name"]):
    out.append(f'{p["name"]} {p["version"]}: {p["license"] or "see license file"}  {p["repository"] or ""}')
    folder = pathlib.Path(p["manifest_path"]).parent
    for file in sorted(f for f in folder.iterdir() if f.is_file() and f.name.upper().startswith(STARTS)):
        texts.setdefault(file.read_text("utf-8", "replace").strip(), []).append(p["name"])
font = pathlib.Path("ui/fonts/OFL.txt").read_text("utf-8").strip()
texts.setdefault(font, []).append("Bagel Fat One font")
for text, names in texts.items():
    out += ["\n" + "=" * 78, "Applies to: " + ", ".join(sorted(set(names))) + "\n", text]
pathlib.Path(target).write_text("\n".join(out) + "\n", "utf-8")
print(len(seen), "components,", len(texts), "texts")
