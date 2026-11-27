"""Launch the GPUI prototype, wait for its window, screenshot the client area, report timing and memory, then close it.

Usage: python -I shoot.py <exe> <out.png> [--wait <seconds>] [--type <text>] [--click x,y]... [--size WxH]
                          [--drag x1,y1,x2,y2] [prototype args...]

To capture an existing window: python -I shoot.py --capture <pid> <hwnd> <out.png>
The prototype's stderr (its timing lines) is printed after it closes.
"""
import ctypes
import ctypes.wintypes as wt
import subprocess
import sys
import time

from PIL import ImageGrab

sys.stdout.reconfigure(encoding="utf-8", errors="replace")

user32 = ctypes.windll.user32
ctypes.windll.shcore.SetProcessDpiAwareness(2)
psapi = ctypes.windll.psapi
kernel32 = ctypes.windll.kernel32

def capture(hwnd, out):
    rect = wt.RECT()
    user32.GetClientRect(hwnd, ctypes.byref(rect))
    gdi32 = ctypes.windll.gdi32
    w, h = rect.right, rect.bottom
    hdc = user32.GetDC(hwnd)
    mem = gdi32.CreateCompatibleDC(hdc)
    bmp = gdi32.CreateCompatibleBitmap(hdc, w, h)
    gdi32.SelectObject(mem, bmp)
    # PW_CLIENTONLY | PW_RENDERFULLCONTENT: captures DirectX/composition content even when covered.
    ok = user32.PrintWindow(hwnd, mem, 0x1 | 0x2)
    class BIH(ctypes.Structure):
        _fields_ = [("biSize", wt.DWORD), ("biWidth", ctypes.c_long), ("biHeight", ctypes.c_long), ("biPlanes", wt.WORD),
                    ("biBitCount", wt.WORD), ("biCompression", wt.DWORD), ("biSizeImage", wt.DWORD), ("biXPelsPerMeter", ctypes.c_long),
                    ("biYPelsPerMeter", ctypes.c_long), ("biClrUsed", wt.DWORD), ("biClrImportant", wt.DWORD)]
    header = BIH(ctypes.sizeof(BIH), w, -h, 1, 32, 0, 0, 0, 0, 0, 0)
    buffer = ctypes.create_string_buffer(w * h * 4)
    gdi32.GetDIBits(mem, bmp, 0, h, buffer, ctypes.byref(header), 0)
    from PIL import Image
    Image.frombuffer("RGB", (w, h), buffer, "raw", "BGRX", 0, 1).save(out)
    gdi32.DeleteObject(bmp); gdi32.DeleteDC(mem); user32.ReleaseDC(hwnd, hdc)
    if not ok:
        raise RuntimeError("PrintWindow failed")
    return rect


# Capture a specific window belonging to a caller-owned process without launching or closing it.
if sys.argv[1:2] == ["--capture"]:
    pid, hwnd, out = sys.argv[2:]
    owner = wt.DWORD()
    user32.GetWindowThreadProcessId(int(hwnd), ctypes.byref(owner))
    if not owner.value or owner.value != int(pid):
        sys.exit("Window does not belong to requested PID")
    capture(int(hwnd), out)
    sys.exit(0)

exe, out, *args = sys.argv[1:]
typed = None
if "--type" in args:  # --type <text>: click the composer and type, through posted window messages (no real cursor)
    at = args.index("--type")
    typed = args[at + 1]
    args = args[:at] + args[at + 2:]
drag = None
if "--drag" in args:  # --drag x1,y1,x2,y2: a posted left-button drag in client coordinates (selection checks)
    at = args.index("--drag")
    drag = [int(v) for v in args[at + 1].split(",")]
    args = args[:at] + args[at + 2:]
clicks = []
while "--click" in args:  # --click x,y[,pause] (repeatable): a posted left click in client coordinates, in order
    at = args.index("--click")
    values = [float(v) for v in args[at + 1].split(",")]
    clicks.append((int(values[0]), int(values[1]), values[2] if len(values) > 2 else 0.8))
    args = args[:at] + args[at + 2:]
hold = 0.0
if "--hold" in args:  # --hold <seconds>: wait after the clicks and typing, before the capture (slow reads)
    at = args.index("--hold")
    hold = float(args[at + 1])
    args = args[:at] + args[at + 2:]
size = None
if "--size" in args:  # --size WxH: resize the window before the capture (wide/narrow layouts)
    at = args.index("--size")
    size = [int(v) for v in args[at + 1].split("x")]
    args = args[:at] + args[at + 2:]
wait = 2.5
if "--wait" in args:  # --wait <seconds>: how long to let data load before the capture
    at = args.index("--wait")
    wait = float(args[at + 1])
    args = args[:at] + args[at + 2:]
TITLE = "ThreadTerm (GPUI prototype)"


def find_window(pid):
    found = []

    @ctypes.WINFUNCTYPE(ctypes.c_bool, wt.HWND, wt.LPARAM)
    def visit(hwnd, _):
        owner = wt.DWORD()
        user32.GetWindowThreadProcessId(hwnd, ctypes.byref(owner))
        if owner.value == pid and user32.IsWindowVisible(hwnd):
            found.append(hwnd)
        return True

    user32.EnumWindows(visit, 0)
    return found[0] if found else None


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


started = time.time()
proc = subprocess.Popen([exe, *args], stderr=subprocess.PIPE, text=True, encoding="utf-8", errors="replace")
hwnd = None
while time.time() - started < 30 and not hwnd:
    time.sleep(0.05)
    hwnd = find_window(proc.pid)
shown = time.time() - started
if not hwnd:
    proc.kill()
    sys.exit("no window")
time.sleep(wait)  # let the data load and fonts, images and the scroll-to-end settle
user32.ShowWindow(hwnd, 9)
user32.SetForegroundWindow(hwnd)
if size:
    user32.SetWindowPos(hwnd, 0, 0, 0, size[0], size[1], 0x2 | 0x4)  # SWP_NOMOVE | SWP_NOZORDER
time.sleep(0.8)
for x, y, pause in clicks:
    at = (y << 16) | x
    user32.PostMessageW(hwnd, 0x0200, 0, at)  # WM_MOUSEMOVE
    time.sleep(0.05)
    user32.PostMessageW(hwnd, 0x0201, 1, at)  # WM_LBUTTONDOWN
    user32.PostMessageW(hwnd, 0x0202, 0, at)  # WM_LBUTTONUP
    time.sleep(pause)
if drag:
    x1, y1, x2, y2 = drag
    at = lambda x, y: (y << 16) | x
    user32.PostMessageW(hwnd, 0x0200, 0, at(x1, y1))
    time.sleep(0.05)
    user32.PostMessageW(hwnd, 0x0201, 1, at(x1, y1))  # WM_LBUTTONDOWN
    for step in range(1, 21):
        time.sleep(0.03)
        user32.PostMessageW(hwnd, 0x0200, 1, at(x1 + (x2 - x1) * step // 20, y1 + (y2 - y1) * step // 20))  # MK_LBUTTON
    time.sleep(0.05)
    user32.PostMessageW(hwnd, 0x0202, 0, at(x2, y2))
    time.sleep(1.5)
if typed:
    lparam = lambda x, y: (y << 16) | x
    user32.PostMessageW(hwnd, 0x0201, 1, lparam(820, 795))  # WM_LBUTTONDOWN in the composer
    user32.PostMessageW(hwnd, 0x0202, 0, lparam(820, 795))
    time.sleep(0.4)
    for ch in typed:
        print(f"post {ch!r} qpc={time.perf_counter():.6f}")
        user32.PostMessageW(hwnd, 0x0102, ord(ch), 1)  # WM_CHAR
        time.sleep(0.12)
    time.sleep(0.6)
time.sleep(hold)
try:
    rect = capture(hwnd, out)
    ws, private = memory(proc.pid)
    print(f"window visible after {shown*1000:.0f} ms; client {rect.right}x{rect.bottom}; working set {ws:.0f} MB, private {private:.0f} MB")
finally:
    proc.terminate()
    try:
        print(proc.communicate(timeout=10)[1])
    except subprocess.TimeoutExpired:
        proc.kill()
