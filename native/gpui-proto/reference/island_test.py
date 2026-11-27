"""Pilot B checks for the native task island (`--island-demo`): placement, focus, open/close, idle CPU and memory.

Usage: python -I island_test.py <exe> <out-dir> [--real-click]

- Posted clicks (no real cursor) open the panel; `--real-click` also clicks once with SendInput at the pill and puts
  the cursor back, which is the only way to exercise WM_MOUSEACTIVATE (the never-take-focus path).
- The foreground window must stay the one that was in front before the island appeared.
"""
import ctypes
import ctypes.wintypes as wt
import subprocess
import sys
import time

from PIL import Image

user32 = ctypes.windll.user32
gdi32 = ctypes.windll.gdi32
kernel32 = ctypes.windll.kernel32
psapi = ctypes.windll.psapi
ctypes.windll.shcore.SetProcessDpiAwareness(2)

exe, out = sys.argv[1], sys.argv[2]
real_click = "--real-click" in sys.argv


def windows_of(pid):
    found = []

    @ctypes.WINFUNCTYPE(ctypes.c_bool, wt.HWND, wt.LPARAM)
    def visit(hwnd, _):
        owner = wt.DWORD()
        user32.GetWindowThreadProcessId(hwnd, ctypes.byref(owner))
        if owner.value == pid and user32.IsWindowVisible(hwnd):
            found.append(hwnd)
        return True

    user32.EnumWindows(visit, 0)
    return found


def rect(hwnd):
    r = wt.RECT()
    user32.GetWindowRect(hwnd, ctypes.byref(r))
    return r.left, r.top, r.right - r.left, r.bottom - r.top


def region(hwnd):
    """The window region's bounding box in window coordinates: the part of the window that exists for the mouse."""
    r = wt.RECT()
    kind = user32.GetWindowRgnBox(hwnd, ctypes.byref(r))
    return (r.left, r.top, r.right - r.left, r.bottom - r.top) if kind > 1 else None


def capture(hwnd, path):
    _, _, w, h = rect(hwnd)
    hdc = user32.GetDC(hwnd)
    mem = gdi32.CreateCompatibleDC(hdc)
    bmp = gdi32.CreateCompatibleBitmap(hdc, w, h)
    gdi32.SelectObject(mem, bmp)
    user32.PrintWindow(hwnd, mem, 0x2)

    class BIH(ctypes.Structure):
        _fields_ = [("biSize", wt.DWORD), ("biWidth", ctypes.c_long), ("biHeight", ctypes.c_long), ("biPlanes", wt.WORD),
                    ("biBitCount", wt.WORD), ("biCompression", wt.DWORD), ("biSizeImage", wt.DWORD),
                    ("biXPelsPerMeter", ctypes.c_long), ("biYPelsPerMeter", ctypes.c_long), ("biClrUsed", wt.DWORD),
                    ("biClrImportant", wt.DWORD)]

    header = BIH(ctypes.sizeof(BIH), w, -h, 1, 32, 0, 0, 0, 0, 0, 0)
    buffer = ctypes.create_string_buffer(w * h * 4)
    gdi32.GetDIBits(mem, bmp, 0, h, buffer, ctypes.byref(header), 0)
    Image.frombuffer("RGBA", (w, h), buffer, "raw", "BGRA", 0, 1).save(path)
    gdi32.DeleteObject(bmp)
    gdi32.DeleteDC(mem)
    user32.ReleaseDC(hwnd, hdc)


class FILETIME(ctypes.Structure):
    _fields_ = [("lo", wt.DWORD), ("hi", wt.DWORD)]


def cpu_seconds(pid):
    handle = kernel32.OpenProcess(0x1000, False, pid)
    c, e, k, u = FILETIME(), FILETIME(), FILETIME(), FILETIME()
    kernel32.GetProcessTimes(handle, ctypes.byref(c), ctypes.byref(e), ctypes.byref(k), ctypes.byref(u))
    kernel32.CloseHandle(handle)
    return ((k.hi << 32 | k.lo) + (u.hi << 32 | u.lo)) / 1e7


class PMC(ctypes.Structure):
    _fields_ = [("cb", wt.DWORD), ("PageFaultCount", wt.DWORD), ("PeakWorkingSetSize", ctypes.c_size_t),
                ("WorkingSetSize", ctypes.c_size_t), ("QuotaPeakPagedPoolUsage", ctypes.c_size_t),
                ("QuotaPagedPoolUsage", ctypes.c_size_t), ("QuotaPeakNonPagedPoolUsage", ctypes.c_size_t),
                ("QuotaNonPagedPoolUsage", ctypes.c_size_t), ("PagefileUsage", ctypes.c_size_t),
                ("PeakPagefileUsage", ctypes.c_size_t), ("PrivateUsage", ctypes.c_size_t)]


def memory(pid):
    handle = kernel32.OpenProcess(0x0410, False, pid)
    pmc = PMC()
    pmc.cb = ctypes.sizeof(PMC)
    psapi.GetProcessMemoryInfo(handle, ctypes.byref(pmc), pmc.cb)
    kernel32.CloseHandle(handle)
    return pmc.WorkingSetSize / 2**20, pmc.PrivateUsage / 2**20


def post_click(hwnd, x, y):
    lparam = (y << 16) | x
    user32.PostMessageW(hwnd, 0x0200, 0, lparam)
    time.sleep(0.05)
    user32.PostMessageW(hwnd, 0x0201, 1, lparam)
    time.sleep(0.05)
    user32.PostMessageW(hwnd, 0x0202, 0, lparam)


class MI(ctypes.Structure):
    _fields_ = [("dx", wt.LONG), ("dy", wt.LONG), ("mouseData", wt.DWORD), ("dwFlags", wt.DWORD), ("time", wt.DWORD),
                ("dwExtraInfo", ctypes.c_size_t)]


class INPUT(ctypes.Structure):
    _fields_ = [("type", wt.DWORD), ("mi", MI)]


def real_click_at(x, y):
    saved = wt.POINT()
    user32.GetCursorPos(ctypes.byref(saved))
    user32.SetCursorPos(x, y)
    time.sleep(0.05)
    for flags in (0x0002, 0x0004):  # left down, left up
        i = INPUT(0, MI(0, 0, 0, flags, 0, 0))
        user32.SendInput(1, ctypes.byref(i), ctypes.sizeof(INPUT))
        time.sleep(0.05)
    time.sleep(0.3)
    user32.SetCursorPos(saved.x, saved.y)


front_before = user32.GetForegroundWindow()
started = time.time()
proc = subprocess.Popen([exe, "--island-demo"], stderr=subprocess.PIPE, text=True, encoding="utf-8", errors="replace")
hwnd = None
while time.time() - started < 20 and not hwnd:
    time.sleep(0.05)
    found = windows_of(proc.pid)
    hwnd = found[0] if found else None
print(f"island visible after {(time.time() - started) * 1000:.0f} ms")
time.sleep(1.5)
x, y, w, h = rect(hwnd)
screen = user32.GetSystemMetrics(0)
print(f"window {x},{y} {w}x{h}; centred: {abs((x + w / 2) - screen / 2) <= 1}")
rx, ry, rw, rh = region(hwnd)
print(f"pill region {rx},{ry} {rw}x{rh}")
capture(hwnd, f"{out}/island-pill.png")
print(f"foreground unchanged after showing: {user32.GetForegroundWindow() == front_before}")

# Client coordinates: the region box minus the frame offset (the client area starts at the window's left edge here).
post_click(hwnd, rx + rw // 2, ry + rh // 2)
time.sleep(0.6)
_, _, w2, h2 = region(hwnd)
print(f"after a posted click: region {w2}x{h2} (panel open: {h2 > rh})")
capture(hwnd, f"{out}/island-panel.png")
print(f"foreground unchanged after the posted click: {user32.GetForegroundWindow() == front_before}")

# Leave: the panel closes 1.4 s after the pointer leaves.
user32.PostMessageW(hwnd, 0x02A3, 0, 0)  # WM_MOUSELEAVE
time.sleep(2.2)
_, _, w3, h3 = region(hwnd)
print(f"after leaving: region {w3}x{h3} (closed: {h3 == rh})")

if real_click:
    real_click_at(x + rx + rw // 2, y + ry + rh // 2)
    time.sleep(0.4)
    print(f"foreground unchanged after a real click: {user32.GetForegroundWindow() == front_before}; panel open: {region(hwnd)[3] > rh}")
    # A click beside the pill must reach the window below (the region ends at the pill).
    print(f"window under a point beside the pill is the island: {user32.WindowFromPoint(wt.POINT(x + 5, y + 5)) == hwnd}")
    user32.PostMessageW(hwnd, 0x02A3, 0, 0)
    time.sleep(2.2)

cpu0, t0 = cpu_seconds(proc.pid), time.time()
time.sleep(10)
cpu1, t1 = cpu_seconds(proc.pid), time.time()
ws, private = memory(proc.pid)
print(f"idle with the pill shown: CPU {(cpu1 - cpu0) / (t1 - t0) * 100:.2f}% of one core over {t1 - t0:.0f} s; working set {ws:.0f} MB, private {private:.0f} MB")
proc.terminate()
try:
    print(proc.communicate(timeout=10)[1])
except subprocess.TimeoutExpired:
    proc.kill()
