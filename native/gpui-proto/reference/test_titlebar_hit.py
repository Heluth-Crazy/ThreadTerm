"""Windows regression test. Run python test_titlebar_hit.py PATH_TO_GPUI_EXE.

Uses the actual GPUI fixture window. WM_NCHITTEST must answer at its supplied
position without moving the cursor, warming hover state, or activating the app.
"""
import ctypes
from ctypes import wintypes
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time

from shoot import find_window, user32


def pack(x, y):
    return ((y & 0xffff) << 16) | (x & 0xffff)


def check(window):
    rect = wintypes.RECT()
    if not user32.GetClientRect(window, ctypes.byref(rect)):
        raise ctypes.WinError()
    scale = user32.GetDpiForWindow(window) / 96
    width = rect.right / scale

    def hit(x):
        p = wintypes.POINT(round(x * scale), round(22 * scale))
        if not user32.ClientToScreen(window, ctypes.byref(p)):
            raise ctypes.WinError()
        return user32.SendMessageW(window, 0x84, 0, pack(p.x, p.y))

    # Wait for the first rendered title row. Both the old and new layouts
    # expose this empty space. A single synthetic move sets a known stale hover.
    filler = width - 300
    deadline = time.monotonic() + 10
    while True:
        user32.SendMessageW(window, 0x200, 0, pack(round(filler * scale), round(22 * scale)))
        if hit(filler) == 2:
            break
        if time.monotonic() > deadline:
            raise AssertionError("fixture title row did not render")
        time.sleep(0.1)

    failures = []
    for name, x, expected in (
        ("maximize", width - 69, 9),
        ("brand", 23, 1),
        ("close", width - 23, 20),
        ("sidebar gap", 110, 2),
        ("minimize", width - 115, 8),
        ("right panel toggle", width - 162, 1),
        ("empty header", filler, 2),
    ):
        actual = hit(x)
        if actual != expected:
            failures.append(f"{name}: expected {expected}, got {actual}")
    if failures:
        raise AssertionError("\n".join(failures))
    print("7 title-bar points passed with stale hover and no client pointer update")


def main(exe):
    with tempfile.TemporaryDirectory(prefix="threadterm-titlebar-") as temp:
        env = dict(os.environ, THREADTERM_NATIVE_DATA=temp, THREADTERM_V3_DATA=temp,
                   THREADTERM_V3_PIPE=rf"\\.\pipe\tt-titlebar-test-{os.getpid()}",
                   WEBVIEW2_USER_DATA_FOLDER=str(Path(temp) / "webview"))
        proc = subprocess.Popen([exe, "--fixture", "--qa-no-activate"], env=env,
                                creationflags=subprocess.CREATE_NO_WINDOW)
        try:
            deadline = time.monotonic() + 15
            while not (window := find_window(proc.pid)):
                if proc.poll() is not None or time.monotonic() > deadline:
                    raise RuntimeError("fixture window did not open")
                time.sleep(0.1)
            check(window)
        finally:
            if proc.poll() is None:
                proc.terminate()
            proc.wait(timeout=10)


if __name__ == "__main__":
    main(sys.argv[1])
