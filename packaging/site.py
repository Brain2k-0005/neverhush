"""Builds the website in all languages: python packaging/site.py <target> <download address> <site address>

English is at the top level, every other language in its own folder. Texts are in web/lang/, the layout in web/page.html."""
import json, pathlib, re, shutil, sys

target, load, site = pathlib.Path(sys.argv[1]), sys.argv[2], sys.argv[3].rstrip("/")
web = pathlib.Path(__file__).resolve().parent.parent / "web"
names = {"en": "English", "de": "Deutsch", "es": "Español", "fr": "Français"}
texts = {code: json.loads((web / f"lang/{code}.json").read_text("utf-8")) for code in names}
page = (web / "page.html").read_text("utf-8")
bench = json.loads((web / "bench.json").read_text("utf-8"))
year, month, day = bench["date"].split("-")
for code, own in texts.items():
    assert own.keys() == texts["en"].keys(), f"{code}: texts differ from English"
shutil.copytree(web / "static", target, dirs_exist_ok=True)
for code, name in names.items():
    top = "" if code == "en" else "../"
    # "#en" means: English is wanted, don't switch to the language of the browser.
    menu = "".join(
        f'<a href="{(top or "./") + ("#en" if c == "en" else c + "/")}" lang="{c}" hreflang="{c}"{" aria-current=page" if c == code else ""}>{n}</a>'
        for c, n in names.items())
    others = "".join(f'<link rel="alternate" hreflang="{c}" href="{site}/{"" if c == "en" else c + "/"}">\n' for c in names)
    # Opening the main address gives you the language of your browser. Nothing is stored for that.
    choose = "" if code != "en" else ('<script>if (!location.hash) { const own = navigator.languages.map(l => l.slice(0, 2)).find(l => '
              f'{json.dumps(list(names))}.includes(l)); if (own && own !== "en") location.replace(own + "/"); }}</script>\n')
    fill = {**texts[code], "lang": code, "top": top, "load": load, "menu": menu, "others": others, "choose": choose}
    # Measurements are only in web/bench.json, here they get the notation of the language.
    number = lambda n: str(n) if code == "en" else str(n).replace(".", ",")
    parts = {k: number(bench[k]) for k in ("neverhush_mb", "soloist_mb", "neverhush_cpu", "soloist_cpu", "size")}
    fill |= parts | {"all_mb": number(bench["neverhush_mb"] + bench["soloist_mb"]),
                     "all_cpu": number(round(bench["neverhush_cpu"] + bench["soloist_cpu"], 1)),
                     "mb": "Mo" if code == "fr" else "MB", "version": bench["version"], "machine": "<br>".join(bench["machine"]),
                     "date": {"en": f"{year}-{month}-{day}", "de": f"{day}.{month}.{year}"}.get(code, f"{day}/{month}/{year}")}
    put = lambda text: re.sub(r"\{\{(\w+)\}\}", lambda m: fill[m[1]], text)
    done = put(put(page))
    unused = [k for k in texts[code] if "{{" + k + "}}" not in page]
    assert not unused, f"unused: {unused}"
    folder = target if code == "en" else target / code
    folder.mkdir(exist_ok=True)
    (folder / "index.html").write_text(done, "utf-8", newline="\n")
    (folder / "privacy.txt").write_text((web / f"privacy/{code}.txt").read_text("utf-8"), "utf-8", newline="\n")
print("website in", len(names), "languages")
