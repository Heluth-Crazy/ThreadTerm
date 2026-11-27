"""Launch the GPUI prototype, wait for its window, screenshot the client area, report timing and memory, then close it.

Usage: python -I shoot.py <exe> <out.png> [--wait <seconds>] [--type <text>] [--type-here] [--enter]
                          [--click|--rclick|--hover x,y[,pause]]... [--size WxH] [--hold <seconds>]
                          [--drag x1,y1,x2,y2] [prototype args...]

To capture an existing window: python -I shoot.py --capture <pid> <hwnd> <out.png>
The prototype's stderr (its timing lines) is printed after it closes. `capture` and `find_window` can be imported.
"""
import ctypes
import ctypes.wintypes as wt
import struct
import subprocess
import sys
import time

from PIL import Image

sys.stdout.reconfigure(encoding="utf-8", errors="replace")

user32 = ctypes.windll.user32
ctypes.windll.shcore.SetProcessDpiAwareness(2)
psapi = ctypes.windll.psapi
kernel32 = ctypes.windll.kernel32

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


def capture(hwnd, out):
    rect = wt.RECT()
    user32.GetClientRect(hwnd, ctypes.byref(rect))
    gdi32 = ctypes.windll.gdi32
    w, h = rect.right, rect.bottom
    hdc = user32.GetDC(hwnd)
    mem = gdi32.CreateCompatibleDC(hdc)
    bmp = gdi32.CreateCompatibleBitmap(hdc, w, h)
    previous = gdi32.SelectObject(mem, bmp)
    try:
        # PW_CLIENTONLY | PW_RENDERFULLCONTENT also captures covered DirectX windows.
        if not user32.PrintWindow(hwnd, mem, 0x1 | 0x2):
            raise RuntimeError("PrintWindow failed")
        gdi32.SelectObject(mem, previous)
        header = struct.pack("<IiiHHIIiiII", 40, w, -h, 1, 32, 0, w * h * 4, 0, 0, 0, 0)
        buffer = ctypes.create_string_buffer(w * h * 4)
        if gdi32.GetDIBits(mem, bmp, 0, h, buffer, header, 0) != h:
            raise RuntimeError("GetDIBits failed")
        Image.frombuffer("RGB", (w, h), buffer, "raw", "BGRX", 0, 1).save(out)
    finally:
        gdi32.SelectObject(mem, previous)
        gdi32.DeleteObject(bmp)
        gdi32.DeleteDC(mem)
        user32.ReleaseDC(hwnd, hdc)
    return w, h


if __name__ == "__main__" and sys.argv[1:2] == ["--capture"]:
    # Capture a window of a caller-owned process without launching or closing it.
    pid, hwnd, out = sys.argv[2:]
    owner = wt.DWORD()
    user32.GetWindowThreadProcessId(int(hwnd), ctypes.byref(owner))
    if not owner.value or owner.value != int(pid):
        sys.exit("Window does not belong to requested PID")
    capture(int(hwnd), out)
    sys.exit(0)

if __name__ == "__main__":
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
    FLAGS = ("--click", "--rclick", "--hover")
    while any(flag in args for flag in FLAGS):  # --click / --rclick / --hover x,y[,pause] (repeatable), in order
        at = min(args.index(flag) for flag in FLAGS if flag in args)
        values = [float(v) for v in args[at + 1].split(",")]
        clicks.append((int(values[0]), int(values[1]), values[2] if len(values) > 2 else 0.8, args[at][2:]))
        args = args[:at] + args[at + 2:]
    type_here = "--type-here" in args
    if type_here:
        args.remove("--type-here")
    enter = "--enter" in args  # --enter: press Return after typing (the composer sends on Enter)
    if enter:
        args.remove("--enter")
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
    for x, y, pause, kind in clicks:
        at = (y << 16) | x
        user32.PostMessageW(hwnd, 0x0200, 0, at)  # WM_MOUSEMOVE
        time.sleep(0.05)
        if kind == "rclick":
            user32.PostMessageW(hwnd, 0x0204, 2, at)  # WM_RBUTTONDOWN
            user32.PostMessageW(hwnd, 0x0205, 0, at)  # WM_RBUTTONUP
        elif kind == "click":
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
        if not type_here:  # --type-here: type into whatever has focus (a palette, a dialog) instead of the composer
            user32.PostMessageW(hwnd, 0x0201, 1, lparam(820, 795))  # WM_LBUTTONDOWN in the composer
            user32.PostMessageW(hwnd, 0x0202, 0, lparam(820, 795))
            time.sleep(0.4)
        for ch in typed:
            print(f"post {ch!r} qpc={time.perf_counter():.6f}")
            user32.PostMessageW(hwnd, 0x0102, ord(ch), 1)  # WM_CHAR
            time.sleep(0.12)
        time.sleep(0.6)
        if enter:
            user32.PostMessageW(hwnd, 0x0100, 0x0D, 0x001C0001)  # WM_KEYDOWN VK_RETURN
            user32.PostMessageW(hwnd, 0x0101, 0x0D, 0xC01C0001)  # WM_KEYUP
            time.sleep(0.4)
    time.sleep(hold)
    w, h = capture(hwnd, out)
    ws, private = memory(proc.pid)
    print(f"window visible after {shown*1000:.0f} ms; client {w}x{h}; working set {ws:.0f} MB, private {private:.0f} MB")
    proc.terminate()
    try:
        print(proc.communicate(timeout=10)[1])
    except subprocess.TimeoutExpired:
        proc.kill()
