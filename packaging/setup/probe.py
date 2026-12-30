"""Only for the build machine: clicks through the Windows installer in every language and takes a picture of each page.

Then checks updating while Neverhush runs, and removing it: probe.py <installer> <picture folder> [<trial build>]
With a trial build, Neverhush also has to update itself, from a server on this machine and signed with a throwaway key.
"""
import ctypes, functools, hashlib, http.server, os, pathlib, shutil, subprocess, sys, tempfile, threading, time, winreg
from ctypes import wintypes
from PIL import ImageGrab

setup, out = os.path.abspath(sys.argv[1]), pathlib.Path(sys.argv[2])
out.mkdir(parents=True, exist_ok=True)
u = ctypes.windll.user32
u.SetProcessDPIAware()
app = pathlib.Path(os.environ["LOCALAPPDATA"]) / "Programs/Neverhush"
data = pathlib.Path(os.environ["USERPROFILE"]) / ".neverhush"
links = [pathlib.Path(os.environ["APPDATA"]) / "Microsoft/Windows/Start Menu/Programs/Neverhush.lnk", pathlib.Path(os.environ["USERPROFILE"]) / "Desktop/Neverhush.lnk"]
each = ctypes.WINFUNCTYPE(ctypes.c_bool, wintypes.HWND, wintypes.LPARAM)


def text(h):
    b = ctypes.create_unicode_buffer(400)
    u.GetWindowTextW(h, b, 400)
    return b.value


def kind(h):
    b = ctypes.create_unicode_buffer(100)
    u.GetClassNameW(h, b, 100)
    return b.value


def windows(parent=None):
    found = []
    add = each(lambda h, _: found.append(h) or True)
    u.EnumChildWindows(parent, add, 0) if parent else u.EnumWindows(add, 0)
    return [h for h in found if u.IsWindowVisible(h)]


def wait(what, seconds=40):
    end = time.time() + seconds
    while time.time() < end:
        if got := what():
            return got
        time.sleep(.2)
    return None


def wizard():
    return next((h for h in windows() if kind(h) == "TWizardForm"), None)


def picture(h, name):
    u.SetForegroundWindow(h)
    time.sleep(.5)
    r = wintypes.RECT()
    u.GetWindowRect(h, ctypes.byref(r))
    ImageGrab.grab((r.left, r.top, r.right, r.bottom)).save(out / f"{name}.png")


def click(h):
    u.PostMessageW(h, 0x00F5, 0, 0)


def running():
    return "Neverhush.exe" in subprocess.run(["tasklist"], capture_output=True, text=True).stdout


def entry():
    try:
        with winreg.OpenKey(winreg.HKEY_CURRENT_USER, r"Software\Microsoft\Windows\CurrentVersion\Uninstall\{6F0B0C0E-6C1B-4B7E-9E53-6E6576657268}_is1") as k:
            return winreg.QueryValueEx(k, "DisplayName")[0]
    except OSError:
        return None


def check(name, good):
    print("ok  " if good else "BAD ", name, flush=True)
    bad.append(name) if not good else None


bad = []
for lang in ("en", "de", "es", "fr"):
    subprocess.Popen([setup, f"/LANG={lang}"])
    h = wait(wizard)
    if not h:
        ImageGrab.grab().save(out / f"{lang}-nothing.png")
        check(f"{lang}: window opens", False)
        continue
    pages = 0
    for page in range(1, 20):
        time.sleep(.6)
        if not u.IsWindow(h):
            break
        picture(h, f"{lang}-{page}")
        pages = page
        kids = windows(h)
        boxes = [k for k in kids if kind(k) == "TNewRadioButton"]
        if boxes and lang == "en":
            nexts = [k for k in kids if kind(k) == "TNewButton"]
            print("terms: buttons", [(text(k), bool(u.IsWindowEnabled(k))) for k in nexts])
        if boxes:
            click(boxes[0])
            time.sleep(.3)
        # The first button that isn't "Back" or "Cancel": Inno names no control, so the order from left to right decides.
        buttons = sorted((k for k in kids if kind(k) == "TNewButton"), key=lambda k: (lambda r: (u.GetWindowRect(k, ctypes.byref(r)), r.left)[1])(wintypes.RECT()))
        names = [text(k) for k in buttons]
        print(lang, page, names, flush=True)
        go = [k for k in buttons if any(w in text(k).replace("&", "") for w in ("Next", "Install", "Finish", "Weiter", "Fertig", "Siguiente", "Instalar", "Finalizar", "Suivant", "Installer", "Terminer"))]
        seen = [text(k) for k in kids if kind(k) == "TNewStaticText"]
        if go:
            click(go[-1])
        wait(lambda: not u.IsWindow(h) or [text(k) for k in windows(h) if kind(k) == "TNewStaticText"] != seen, 10)
    check(f"{lang}: {pages} pages", pages >= 6)
    check(f"{lang}: Neverhush starts at the end", bool(wait(running, 15)))
    time.sleep(3)
    ImageGrab.grab().save(out / f"{lang}-started.png")

check("program, start menu, removal entry", (app / "Neverhush.exe").is_file() and links[0].is_file() and entry() == "Neverhush")
check("no desktop icon unless asked", not links[1].exists())
check("texts are next to the program", all((app / f).is_file() for f in ("README.txt", "PRIVACY.txt", "LICENSE.txt", "LICENSES.txt")))

print("== update while it runs")
data.mkdir(exist_ok=True)
(data / "keep.txt").write_text("keep")
before = (app / "Neverhush.exe").stat().st_mtime_ns
assert running()
(app / "README.txt").write_text("old")
code = subprocess.run([setup, "/VERYSILENT", "/TASKS=desktop"], timeout=120).returncode
check("silent update", code == 0 and (app / "README.txt").read_text("utf-8") != "old")
check("it runs again afterwards", bool(wait(running, 10)))
check("desktop icon on request", links[1].is_file())
time.sleep(3)

if len(sys.argv) > 3:
    print("== Neverhush updates itself")
    exe, folder = app / "Neverhush.exe", data / "update"
    end = lambda: (subprocess.run(["taskkill", "/f", "/im", "Neverhush.exe"], capture_output=True), wait(lambda: not running(), 10), time.sleep(1))
    sum_of = lambda p: hashlib.sha256(p.read_bytes()).hexdigest()
    new = sum_of(exe)
    web = pathlib.Path(tempfile.mkdtemp())
    shutil.copy(setup, web / "Neverhush-Setup.exe")
    bash = r"C:\Program Files\Git\bin\bash.exe"
    sh = lambda line: subprocess.run([bash, "-c", line], check=True, capture_output=True, text=True).stdout.strip()
    at = web.as_posix()
    sh(f"openssl genpkey -algorithm ed25519 -out '{at}/key.pem'")
    public = sh(f"openssl pkey -in '{at}/key.pem' -pubout -outform DER | tail -c 32 | xxd -p -c 32")
    sign = lambda version: sh(f"bash packaging/sign.sh {version} '{at}/key.pem' '{at}/Neverhush-Setup.exe' '{at}'")
    quiet = type("Quiet", (http.server.SimpleHTTPRequestHandler,), {"log_message": lambda *a: None})
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), functools.partial(quiet, directory=at))
    threading.Thread(target=server.serve_forever, daemon=True).start()
    env = os.environ | {"NEVERHUSH_UPDATE": f"http://127.0.0.1:{server.server_port}", "NEVERHUSH_REAL": "1"}

    def trial(script, key=public):
        """Puts the trial build in the place of the installed program and lets it run."""
        end()
        shutil.copy(sys.argv[3], exe)
        return subprocess.Popen([exe], env=env | {"NEVERHUSH_UPDATE_KEY": key, "NEVERHUSH_DEMO": script})

    def fresh():
        end()
        shutil.rmtree(folder, ignore_errors=True)

    replaced = lambda: exe.exists() and sum_of(exe) == new

    sign("99.0.0")
    fresh(); trial("8 quit").wait(60)
    check("closing installs the update", bool(wait(replaced, 60)))
    time.sleep(4)
    check("and leaves Neverhush closed", not running())

    fresh(); trial("8 restart 9").wait(60)
    check("restarting installs the update", bool(wait(replaced, 60)))
    check("and opens Neverhush again", bool(wait(running, 30)))

    fresh(); trial("60"); check("downloads in the background", bool(wait((folder / "update.json").is_file, 20)))
    # As if the computer had been switched off: the next start has to install it.
    end(); trial("60")
    check("the next start catches up", bool(wait(replaced, 60)))
    check("and Neverhush opens", bool(wait(running, 30)))

    time.sleep(3); end(); time.sleep(32)
    for n in (2, 3):
        p = trial("5 quit"); p.wait(60); time.sleep(12)
        print("tried", (folder / "tried").read_text().split() if (folder / "tried").exists() else None, "replaced", replaced())
        # The installed program would ask the real download page after half a minute, find itself up to date and clean up.
        end(); time.sleep(22)
    check("gives up after two tries", (folder / "tried").read_text().split() == ["99.0.0"] * 2 and not replaced())

    fresh(); trial("8 quit", "00" * 32).wait(60); time.sleep(3)
    check("ignores someone else's signature", not folder.exists() and not replaced())
    with open(web / "Neverhush-Setup.exe", "r+b") as f:
        f.seek(5000); f.write(b"changed")
    fresh(); trial("8 quit").wait(60); time.sleep(3)
    check("ignores a changed installer", not folder.exists() and not replaced())
    sign("0.0.1")
    fresh(); trial("8 quit").wait(60); time.sleep(3)
    check("ignores an older version", not folder.exists() and not replaced())
    fresh()
    subprocess.run([setup, "/VERYSILENT", "/OPEN=1"], timeout=120)
    check("opens on request", bool(wait(running, 15)))

print("== remove while it runs")
subprocess.run([app / "unins000.exe", "/VERYSILENT"], timeout=120)
check("everything is gone", bool(wait(lambda: not (app / "Neverhush.exe").exists() and not any(l.exists() for l in links) and entry() is None, 30)))
check("not running any more", not running())
check("silent removal keeps the settings", (data / "keep.txt").is_file())

# The uninstaller deletes itself last. Installing before that would end up with a second one.
check("the folder is gone too", bool(wait(lambda: not app.exists(), 30)))

print("== remove by hand and forget the settings")
subprocess.run([setup, "/VERYSILENT", "/LANG=de"], timeout=120)
others = set(windows())
subprocess.Popen([app / "unins000.exe"])
for step in ("sure", "forget", "done"):
    # Boxes from Windows are "#32770", the ones Inno draws itself are forms.
    box = wait(lambda: next((h for h in windows() if kind(h) in ("#32770", "TTaskDialogForm", "TMessageForm") and h not in others), None), 30)
    if not box:
        print(step, "no box, but", [(kind(h), text(h)) for h in windows() if h not in others])
        break
    time.sleep(.5)
    ImageGrab.grab().save(out / f"remove-{step}.png")
    yes = [k for k in windows(box) if text(k).replace("&", "") in ("Ja", "Yes", "OK")]
    print(step, repr(text(box)), [text(k) for k in windows(box)], flush=True)
    click(yes[0]) if yes else None
    wait(lambda: not u.IsWindow(box), 20)
check("settings are gone on request", bool(wait(lambda: not data.exists(), 15)))
sys.exit(f"failed: {bad}" if bad else 0)
