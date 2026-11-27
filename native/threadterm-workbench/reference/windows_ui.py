"""Drive the demo's own window, using UI Automation bounds and posted input. Capture DirectX content with PrintWindow."""
import ctypes
from ctypes import wintypes as wt
from contextlib import contextmanager
import json
from pathlib import Path
import subprocess
import time

from PIL import Image

user = ctypes.windll.user32
gdi = ctypes.windll.gdi32
ctypes.windll.shcore.SetProcessDpiAwareness(2)
HERE = Path(__file__).parent
SHOTS = HERE.parent / "shots"


def wait_for(check, description, timeout=10):
    end = time.monotonic() + timeout
    while time.monotonic() < end:
        value = check()
        if value:
            return value
        time.sleep(.15)
    raise AssertionError(description)


def find_window(pid):
    found = []
    @ctypes.WINFUNCTYPE(wt.BOOL, wt.HWND, wt.LPARAM)
    def visit(hwnd, _):
        owner = wt.DWORD()
        user.GetWindowThreadProcessId(hwnd, ctypes.byref(owner))
        if owner.value == pid and user.IsWindowVisible(hwnd) and user.GetWindowTextLengthW(hwnd):
            found.append(hwnd)
        return True
    user.EnumWindows(visit, 0)
    return found[0] if found else None


class Window:
    def __init__(self, handle):
        self.handle = handle

    def layout(self):
        output = subprocess.check_output(["powershell.exe", "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass",
                                          "-File", str(HERE / "layout.ps1"), str(self.handle)], timeout=12,
                                         creationflags=subprocess.CREATE_NO_WINDOW)
        return json.loads(output.decode("utf-8-sig"))

    def click(self, name=None, id=None, index=0, role=None):
        for _ in range(4):
            nodes = self.layout()
            matches = [n for n in nodes if (name is None or n["name"] == name) and (id is None or n["id"] == id) and (role is None or n["role"].endswith(role))]
            if len(matches) > index:
                break
            time.sleep(.2)
        else:
            raise AssertionError(f"missing {name or id!r} in {[(n['id'], n['name']) for n in nodes]}")
        n = matches[index]
        point = wt.POINT(round(n["x"] + n["width"]/2), round(n["y"] + n["height"]/2))
        user.ScreenToClient(self.handle, ctypes.byref(point))
        self.click_xy(point.x, point.y)

    def click_xy(self, x, y):
        pos = (y << 16) | x
        user.PostMessageW(self.handle, 0x0200, 0, pos)
        user.PostMessageW(self.handle, 0x0201, 1, pos)
        time.sleep(.06)
        user.PostMessageW(self.handle, 0x0202, 0, pos)
        time.sleep(.45)

    def type(self, text):
        for ch in text:
            user.PostMessageW(self.handle, 0x0102, ord(ch), 1)
            time.sleep(.018)
        time.sleep(.5)

    def shot(self, name):
        time.sleep(.2)
        rect = wt.RECT()
        user.GetClientRect(self.handle, ctypes.byref(rect))
        w, h = rect.right, rect.bottom
        dc = user.GetDC(self.handle)
        mem = gdi.CreateCompatibleDC(dc)
        bitmap = gdi.CreateCompatibleBitmap(dc, w, h)
        previous = gdi.SelectObject(mem, bitmap)
        try:
            assert user.PrintWindow(self.handle, mem, 3), "PrintWindow failed"
            header = struct_header(w, h)
            data = ctypes.create_string_buffer(w*h*4)
            gdi.SelectObject(mem, previous)
            assert gdi.GetDIBits(mem, bitmap, 0, h, data, header, 0) == h
            image = Image.frombuffer("RGB", (w, h), data, "raw", "BGRX", 0, 1)
            assert len(image.resize((80, 80)).getcolors(6400)) > 12, "blank window capture"
            SHOTS.mkdir(exist_ok=True)
            image.save(SHOTS / (name + ".png"))
        finally:
            gdi.DeleteObject(bitmap)
            gdi.DeleteDC(mem)
            user.ReleaseDC(self.handle, dc)


def struct_header(w, h):
    import struct
    return struct.pack("<IiiHHIIiiII", 40, w, -h, 1, 32, 0, w*h*4, 0, 0, 0, 0)


@contextmanager
def demo(exe, project, env, *options):
    p = subprocess.Popen([exe, project, *options], env=env)
    try:
        hwnd = wait_for(lambda: find_window(p.pid), "demo window did not appear", 30)
        time.sleep(1.1)
        yield Window(hwnd)
    finally:
        p.terminate()
        p.wait(10)


def exercise_ui(exe, project, env, repo, git, client):
    with demo(exe, project, env) as app:
        app.click(id="entry/src")
        app.shot("files")
        app.click(id="entry/src/main.rs")
        app.shot("editor")
        app.click(name="Search", role="Button")
        app.type("workbench")
        app.shot("search")
        app.click(id="hit/src/main.rs/0")
        app.type("native ")
        app.click(name="Save", role="Button")
        wait_for(lambda: "native workbench" in (repo/"src/main.rs").read_text(), "search result did not save at the matched column")
        app.click(name="Search", role="Button")
        app.click(id="hit/src/main.rs/0")
        app.type("unsaved ")
        params = {"projectId": project, "path": "src/main.rs"}
        doc = client.call("filesystem.read", params)
        external = doc["content"] + "// external edit\n"
        client.call("filesystem.write", {**params, "content": external, "expectedFingerprint": doc["fingerprint"]}, True)
        app.click(name="Save", role="Button")
        assert (repo/"src/main.rs").read_text() == external
        app.shot("save-conflict")
        app.click(name="Refresh", role="Button")
        app.click(name="Discard and reload", role="Button")
        app.click(name="Files", role="Button")
        app.click(id="entry/palette.png")
        app.shot("image")
        app.click(name="Files", role="Button")
        app.click(id="entry/binary.dat")
        app.shot("binary-file")
        app.click(name="Files", role="Button")
        app.click(id="entry/large.txt")
        app.click(name="Next", role="Button")
        wait_for(lambda: any(n["name"] == "Previous" and n["enabled"] for n in app.layout()), "large-file page did not advance")
        app.shot("large-file")
        app.click(name="Source Control", role="Button")
        params = {"projectId": project, "path": "settings.json"}
        settings = client.call("filesystem.read", params)
        changed = client.call("filesystem.write", {**params, "content": settings["content"] + "\n", "expectedFingerprint": settings["fingerprint"]}, True)
        # Only a forwarded runtime event can make this new row appear.
        app.click(id="diff/Changes/settings.json")
        client.call("filesystem.write", {**params, "content": settings["content"], "expectedFingerprint": changed["fingerprint"]}, True)
        app.click(name="Back", role="Button")
        app.shot("source-control")
        app.click(id="diff/Changes/src/main.rs")
        app.shot("diff")
        app.click(name="Back", role="Button")
        app.click(name="Stage", role="Button")
        wait_for(lambda: "src/main.rs" in git("diff", "--cached", "--name-only"), "stage")
        app.click(name="Unstage", role="Button", index=1)
        wait_for(lambda: "src/main.rs" not in git("diff", "--cached", "--name-only"), "unstage")
        app.click(name="Discard changes", role="Button")
        app.shot("discard")
        assert "native workbench" in (repo/"src/main.rs").read_text()
        app.click(name="Cancel", role="Button")
        assert git("diff", "--name-only") == "src/main.rs"
        app.click(name="Discard changes", role="Button")
        app.click(name="Discard changes", role="Button")
        wait_for(lambda: git("diff", "--name-only") == "", "confirmed discard")
        app.click(id="commit-message")
        app.type("Commit from the native panel")
        app.click(name="Commit all staged", role="Button")
        wait_for(lambda: git("log","-1","--format=%s") == "Commit from the native panel", "commit")
        app.click(name="main", role="Button")
        app.shot("branches")
        app.click(name="feature/native-panel", role="Button")
        wait_for(lambda: git("branch","--show-current") == "feature/native-panel", "checkout")
        app.click(name="Agent changes", role="Button")
        app.shot("agent-changes")
        app.click(id="review/notes.md")
        app.shot("review-diff")
    with demo(exe, project, env, "--zh", "--light") as app:
        app.click(name="源代码管理", role="Button")
        app.shot("source-control-zh-light")
    print("PASS native panel input, navigation, file save, SCM actions and PrintWindow captures", flush=True)
