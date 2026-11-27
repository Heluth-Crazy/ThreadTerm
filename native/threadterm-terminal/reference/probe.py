"""Windows release probe. Run with python -I probe.py [--light] [--quick].
Creates its own contract-21 runtime, pipe, shell and profile for each invocation.
"""
import argparse
import ctypes as ct
from ctypes import wintypes as wt
import hashlib
import hmac
import json
import os
import re
from pathlib import Path
import struct
import subprocess
import sys
import tempfile
import time
import uuid
from PIL import Image, ImageChops

CRATE = Path(__file__).resolve().parents[1]
RUNTIME = Path('D:/project/ThreadTerm/ThreadTerm-v3/runtime/target/release/threadterm-v3-runtime.exe')
QA = Path('D:/project/ThreadTerm/tt-qa-temp/gpui-terminal')
user = ct.windll.user32
gdi = ct.windll.gdi32
kernel = ct.windll.kernel32
ct.windll.shcore.SetProcessDpiAwareness(2)


def until(fn, timeout=20):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        result = fn()
        if result:
            return result
        time.sleep(.04)
    raise TimeoutError(getattr(fn, '__name__', 'probe'))


class Control:
    def __init__(self, pipe, data):
        self.stream = open(pipe + '-control', 'r+b', buffering=0)
        challenge = self.read()
        assert challenge['kind'] == 'challenge' and challenge['contract'] == 21
        name = 'gpui-terminal-qa-' + uuid.uuid4().hex
        nonce = challenge['nonce']
        secret = (data / 'runtime.credential').read_text().strip().encode()
        def proof(message):
            return hmac.new(secret, message.encode(), hashlib.sha256).hexdigest()
        self.send(dict(kind='auth', clientId=name, protocol=1, contract=21, nonce=nonce,
                       hmac=proof(f'1:{name}:{nonce}')))
        reply = self.read()
        assert reply['kind'] == 'authenticated' and reply['principal'] == name
        assert hmac.compare_digest(reply['hmac'], proof(f'server:1:{name}:{nonce}'))

    def exact(self, length):
        data = bytearray()
        while len(data) < length:
            part = self.stream.read(length - len(data))
            if not part:
                raise EOFError('control pipe closed')
            data.extend(part)
        return data

    def read(self):
        n, = struct.unpack('<I', self.exact(4))
        assert n <= 8 * 1024 * 1024
        return json.loads(self.exact(n))

    def send(self, msg):
        body = json.dumps(msg).encode()
        self.stream.write(struct.pack('<I', len(body)) + body)

    def rpc(self, method, **params):
        tag = uuid.uuid4().hex
        self.send(dict(v=1, id=tag, method=method, params=params))
        while True:
            reply = self.read()
            if reply.get('id') == tag:
                if 'error' in reply:
                    raise RuntimeError((method, reply['error']))
                return reply['result']


def window_for(pid):
    handles = []
    @ct.WINFUNCTYPE(wt.BOOL, wt.HWND, wt.LPARAM)
    def visit(hwnd, unused):
        owner = wt.DWORD()
        user.GetWindowThreadProcessId(hwnd, ct.byref(owner))
        if owner.value == pid and user.IsWindowVisible(hwnd):
            title = ct.create_unicode_buffer(256)
            user.GetWindowTextW(hwnd, title, len(title))
            if 'ThreadTerm Terminal' in title.value:
                handles.append(hwnd)
        return True
    user.EnumWindows(visit, 0)
    return handles[0] if handles else None


def shoot(hwnd, path):
    rect = wt.RECT()
    user.GetClientRect(hwnd, ct.byref(rect))
    w, h = rect.right, rect.bottom
    hdc = user.GetDC(hwnd)
    mem = gdi.CreateCompatibleDC(hdc)
    bitmap = gdi.CreateCompatibleBitmap(hdc, w, h)
    old = gdi.SelectObject(mem, bitmap)
    try:
        assert user.PrintWindow(hwnd, mem, 3), 'PrintWindow'
        gdi.SelectObject(mem, old)
        info = struct.pack('<IiiHHIIiiII', 40, w, -h, 1, 32, 0, 0, 0, 0, 0, 0)
        pixels = ct.create_string_buffer(w * h * 4)
        assert gdi.GetDIBits(mem, bitmap, 0, h, pixels, info, 0) == h
        image = Image.frombuffer('RGB', (w, h), pixels, 'raw', 'BGRX', 0, 1)
        assert len(image.resize((240, 120)).getcolors(28800)) > 10, 'empty capture'
        if path is not None:
            image.save(path)
        return image
    finally:
        gdi.DeleteObject(bitmap)
        gdi.DeleteDC(mem)
        user.ReleaseDC(hwnd, hdc)


class Memory(ct.Structure):
    _fields_ = [('cb', wt.DWORD), ('faults', wt.DWORD)] + [
        (k, ct.c_size_t) for k in ('peak', 'working', 'pp', 'p', 'np', 'n', 'pf', 'ppf', 'private')]


def metrics(proc):
    handle = wt.HANDLE(int(proc._handle))
    info = Memory()
    info.cb = ct.sizeof(info)
    assert ct.windll.psapi.GetProcessMemoryInfo(handle, ct.byref(info), info.cb)
    times = [ct.c_uint64() for _ in range(4)]
    assert kernel.GetProcessTimes(handle, *(ct.byref(v) for v in times))
    return (info.working / 2**20, info.private / 2**20, (times[2].value + times[3].value) / 1e7)


def type_command(hwnd, text):
    for c in text:
        user.PostMessageW(hwnd, 0x102, ord(c), 1)
    user.PostMessageW(hwnd, 0x100, 13, 0x001c0001)
    user.PostMessageW(hwnd, 0x101, 13, 0xc01c0001)

def wheel(hwnd, notches):
    point = wt.POINT(100, 100)
    user.ClientToScreen(hwnd, ct.byref(point))
    for _ in range(abs(notches)):
        user.PostMessageW(hwnd, 0x20a, ((120 if notches>0 else -120) & 65535) << 16,
                          (point.x & 65535) | ((point.y & 65535) << 16))
        time.sleep(.015)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--light', action='store_true')
    parser.add_argument('--quick', action='store_true')
    parser.add_argument('--debug', action='store_true', help='exercise a debug build, saving captures in scratch')
    opts = parser.parse_args()
    QA.mkdir(parents=True, exist_ok=True)
    root = Path(tempfile.mkdtemp(prefix='probe-', dir=QA))
    data, home, temp = (root / x for x in ('data', 'home', 'temp'))
    for d in (data, home, temp):
        d.mkdir()
    pipe = r'\\.\pipe\tt-gpui-terminal-' + uuid.uuid4().hex
    env = dict(os.environ, THREADTERM_V3_PIPE=pipe, THREADTERM_V3_DATA=str(data), HOME=str(home),
               USERPROFILE=str(home), TEMP=str(temp), TMP=str(temp), APPDATA=str(home), LOCALAPPDATA=str(home))
    profile = 'debug' if opts.debug else 'release'
    exe = CRATE.parent / f'gpui-proto/target/{profile}/examples/terminal-demo.exe'
    shots = (root if opts.debug else CRATE) / 'shots'
    shots.mkdir(exist_ok=True)
    mode = 'light' if opts.light else 'dark'
    print(root, flush=True)
    session = control = demo = None
    logpath = root / 'demo.log'
    def log():
        return logpath.read_text(encoding='utf-8', errors='replace')
    def demo_start(first=False):
        flags = ['--light'] if opts.light else []
        if first and opts.light:
            flags.append('--probe-ime')
        return subprocess.Popen([exe, '--session', session, '--probe', *flags],
                                env=env, cwd=root, stderr=demo_log, creationflags=subprocess.CREATE_NO_WINDOW)
    def close(proc, hwnd):
        assert user.PostMessageW(hwnd, 0x10, 0, 0)
        assert proc.wait(timeout=15) == 0
        assert 'lease released' in log()
    with (root/'runtime.log').open('w') as rt_log, logpath.open('wb') as demo_log:
        runtime = subprocess.Popen([RUNTIME], env=env, cwd=root, stdout=rt_log, stderr=rt_log,
                                   creationflags=subprocess.CREATE_NO_WINDOW)
        try:
            def connect():
                if runtime.poll() is not None:
                    raise RuntimeError((root/'runtime.log').read_text())
                try:
                    return Control(pipe, data)
                except (FileNotFoundError, PermissionError):
                    return None
            control = until(connect)
            session = control.rpc('session.create', cwd=str(root), mode='terminal', provider='shell',
                                  executable='cmd.exe', args=['/d', '/q'], title='Terminal QA',
                                  operationId=uuid.uuid4().hex)['id']
            demo = demo_start(first=True)
            hwnd = until(lambda: window_for(demo.pid))
            until(lambda: any(ln.startswith('frame ') and int(ln.split()[2]) > 0 for ln in log().splitlines()))
            time.sleep(.4)
            (root/'sample.py').write_text(
                'import ctypes as c\n'
                'h=c.windll.kernel32.GetStdHandle(-11); mode=c.c_ulong()\n'
                'assert c.windll.kernel32.GetConsoleMode(h,c.byref(mode))\n'
                'assert c.windll.kernel32.SetConsoleMode(h,mode.value|4)\n'
                'print("\\x1b[2J\\x1b[H",end="")\n'
                'print("TTQA-SHELL")\n'
                'print("\\x1b[1;34m16 colors\\x1b[0m   \\x1b[38;5;202m256 colors\\x1b[0m   \\x1b[38;2;93;171;99mtrue color\\x1b[0m")\n'
                'print("\\x1b[1mBold\\x1b[0m   \\x1b[2mDim\\x1b[0m   \\x1b[3mItalic\\x1b[0m   \\x1b[4mUnderline\\x1b[0m   \\x1b[7mInverse\\x1b[0m")\n'
                'print("TTQA-中文  终端  🙂  e\\u0301  |")\n', encoding='utf-8')
            command = lambda script: f'"{sys.executable}" -I {script}.py'
            type_command(hwnd, command('sample'))
            until(lambda: 'TTQA-中文' in log())
            type_command(hwnd, 'echo TTQA-输入已提交')
            until(lambda: 'TTQA-输入已提交' in log())
            time.sleep(.4)
            shell_image = shoot(hwnd, shots / f'{mode}-shell.png')
            if opts.light:
                scale = user.GetDpiForWindow(hwnd) / 96
                def point_at(x, y):
                    return round(x * scale) | (round(y * scale) << 16)
                user.PostMessageW(hwnd, 0x201, 1, point_at(1, 8))
                for x in range(2, 79, 4):
                    user.PostMessageW(hwnd, 0x200, 1, point_at(x, 8))
                user.PostMessageW(hwnd, 0x202, 0, point_at(78, 8))
                time.sleep(.3)
                selected = shoot(hwnd, shots / 'light-selection.png')
                region = (0,0,round(76*scale),round(16*scale))
                delta = ImageChops.difference(shell_image.crop(region), selected.crop(region))
                assert sum(delta.convert('L').point(lambda p: 255 if p>5 else 0).histogram()[1:]) > 100
            before = metrics(demo)
            wall = time.monotonic()
            time.sleep(10)
            after = metrics(demo)
            results = dict(idle_working_MiB=after[0], idle_private_MiB=after[1],
                           idle_one_core_pct=(after[2]-before[2])*100/(time.monotonic()-wall))
            user.SetWindowPos(hwnd, 0, 0, 0, 730, 405, 0x16)
            time.sleep(.5)
            (root/'geometry.py').write_text('import os\ns=os.get_terminal_size()\nprint(f"TTQA-GRID {s.columns}x{s.lines}")\n')
            type_command(hwnd, command('geometry'))
            until(lambda: 'TTQA-GRID ' in log())
            results['resize'] = log().split('TTQA-GRID ')[-1].split()[0].split('|')[0]
            grids = [s.split()[1] for s in log().splitlines() if s.startswith('grid ')]
            assert len(set(grids)) >= 2 and grids[-1] == results['resize'], (grids, results)
            shoot(hwnd, shots / f'{mode}-resize.png')
            if opts.light:
                import base64
                type_command(hwnd, 'echo TTQA-IME-BEGIN')
                until(lambda: 'ime marked' in log())
                time.sleep(.25)
                window = control.rpc('terminal.read', sessionId=session, tail=True, limit=8192)
                raw = base64.b64decode(window['data'])
                assert b'nihao' not in raw and '你好'.encode() not in raw
                shoot(hwnd, shots / 'light-composition.png')
                until(lambda: 'TTQA-COMPOSE-你好' in log())
                results['gpui_composition'] = True
            close(demo, hwnd)
            previous_len = len(log())
            demo = demo_start()
            hwnd = until(lambda: window_for(demo.pid))
            until(lambda: 'TTQA-中文' in log()[previous_len:])
            results['replayed_after_reopen'] = True
            if not opts.quick:
                script = CRATE / 'reference/flood.py'
                (root/'flood.py').write_bytes(script.read_bytes())
                tail = lambda: control.rpc('terminal.read', sessionId=session, tail=True, limit=1)['nextCursor']
                baseline = tail()
                started = time.time()
                type_command(hwnd, command('flood'))
                posted, samples = [], []
                start_log = len(log())
                until(lambda: any(l.startswith('frame ') and int(l.split()[2]) > baseline + 65536
                                  for l in log()[start_log:].splitlines()))
                while 'TTQA-FLOOD-END' not in log()[start_log:]:
                    if time.time()-started > 180 or demo.poll() is not None:
                        raise TimeoutError('flood did not finish')
                    samples.append(metrics(demo)[:2])
                    if len(samples) % 3 == 1:
                        posted.append(time.time())
                        user.PostMessageW(hwnd, 0x102, ord('~'), 1)
                    time.sleep(.14)
                time.sleep(.3)
                end = tail()
                until(lambda: any(l.startswith('frame ') and int(l.split()[2]) == end for l in log().splitlines()))
                frames = [(float(l.split()[1]), int(l.split()[2])) for l in log().splitlines() if l.startswith('frame ')]
                progress = [(t,n) for t,n in frames if t >= started and n >= baseline]
                done = next(t for t,n in progress if n >= end)
                # First sustained live output through the last advancing snapshot. Exclude
                # posting the shell command, process startup and the quiet prompt afterwards.
                times = [t for i,(t,n) in enumerate(progress) if n > baseline+65536
                         and (i == 0 or n > progress[i-1][1]) and t <= done]
                gaps = [(b-a)*1000 for a,b in zip(times,times[1:])]
                consumed = [float(l.split()[1]) for l in log().splitlines() if l.startswith('key ')]
                assert len(consumed) == len(posted) and len(posted) >= 2
                latency = [(a-b)*1000 for a,b in zip(consumed,posted)]
                echoed = {}
                for line in log()[start_log:].splitlines():
                    if line.startswith('frame '):
                        for key in re.findall(r'TTQA-KEY-(\d{6})', line):
                            echoed.setdefault(int(key), float(line.split()[1]))
                echo_latency = [(t-posted[n-1])*1000 for n,t in echoed.items() if 0 < n <= len(posted)]
                assert len(echo_latency) >= 2, 'child echo missing from flood frames'
                pct = lambda series, q: sorted(series)[round((len(series)-1)*q)]
                results.update(bytes=end-baseline, seconds=done-started, frames=len(times), frame_p95_ms=pct(gaps,.95),
                               frame_max_ms=max(gaps), input_count=len(posted), dispatch_p95_ms=pct(latency,.95),
                               dispatch_max_ms=max(latency), peak_working_MiB=max(a for a,b in samples),
                               echo_frames=len(echo_latency), post_to_echo_frame_p95_ms=pct(echo_latency,.95),
                               post_to_echo_frame_max_ms=max(echo_latency),
                               peak_private_MiB=max(b for a,b in samples), final_working_MiB=samples[-1][0],
                               final_private_MiB=samples[-1][1])
                assert end-baseline >= 20_000_000, results
                assert 'after a gap' not in log()[start_log:] and 'Reconnecting output:' not in log()[start_log:]
                shoot(hwnd, shots / f'{mode}-flood.png')
                at = len(log())
                wheel(hwnd, 15)
                def scrolled():
                    lines = [l for l in log()[at:].splitlines() if l.startswith('frame ')]
                    return lines and 'TTQA-FLOOD-END' not in lines[-1]
                until(scrolled)
                wheel(hwnd, -18)
                until(lambda: 'TTQA-FLOOD-END' in log()[at:].splitlines()[-1])
                results['wheel_scrollback'] = True
            close(demo, hwnd)
            print(json.dumps(results, indent=2), flush=True)
            (root/'metrics.json').write_text(json.dumps(results, indent=2))
        finally:
            if demo is not None and demo.poll() is None:
                demo.kill()
                demo.wait()
            try:
                if control and runtime.poll() is None:
                    if session:
                        control.rpc('session.stop', sessionId=session, force=True, operationId=uuid.uuid4().hex)
                    control.rpc('runtime.shutdown', operationId=uuid.uuid4().hex)
            finally:
                if control:
                    control.stream.close()
                try:
                    runtime.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    runtime.kill()
                    runtime.wait()


if __name__ == '__main__':
    main()
