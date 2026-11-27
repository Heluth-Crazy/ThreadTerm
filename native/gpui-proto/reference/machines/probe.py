"""Two isolated release runtimes, native Computers windows, PrintWindow evidence.

Run with the path to a private copy of the native exe. Requires Pillow, Windows
English OCR and zxing-cpp (install in the scratch qa-packages directory or venv).
The QA shell terminal is cmd /D with an explicit marker. No chat is launched.
"""
import base64
import ctypes
import ctypes.wintypes as wt
import hashlib
import hmac
import json
import os
from pathlib import Path
import shutil
import struct
import subprocess
import sys
import tempfile
import time
import uuid

from PIL import Image
HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[3]
SCRATCH = Path("D:/project/ThreadTerm/tt-qa-temp/gpui-machines")
RUNTIME = Path("D:/project/ThreadTerm/ThreadTerm-v3/runtime/target/release/threadterm-v3-runtime.exe")
SHOTS = HERE.parent.parent / "shots/machines"
sys.path.insert(0, str(SCRATCH / "qa-packages"))
import zxingcpp

user32 = ctypes.windll.user32
ctypes.windll.shcore.SetProcessDpiAwareness(2)
new_id = lambda: str(uuid.uuid4())


def until(label, check, seconds=30):
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        value = check()
        if value:
            return value
        time.sleep(.2)
    raise AssertionError("Timed out waiting for " + label)


class Admin:
    def __init__(self, env):
        pipe = env["THREADTERM_V3_PIPE"]
        assert pipe.startswith(r"\\.\pipe\tt-native-machines-")
        data = Path(env["THREADTERM_V3_DATA"])
        assert data.resolve().is_relative_to(SCRATCH.resolve())
        until("runtime credential", (data / "runtime.credential").is_file)

        def connect():
            try:
                return open(pipe + "-control", "r+b", buffering=0)
            except OSError:
                return None
        self.io = until("isolated pipe", connect)
        challenge = self.read()
        assert challenge["kind"] == "challenge" and challenge["contract"] in (21, 22)
        secret = (data / "runtime.credential").read_text().strip().encode()
        client = new_id()
        value = f'1:{client}:{challenge["nonce"]}'
        proof = lambda message: hmac.new(secret, message.encode(), hashlib.sha256).hexdigest()
        self.send(dict(kind="auth", clientId=client, nonce=challenge["nonce"], protocol=1,
                       contract=challenge["contract"], hmac=proof(value)))
        reply = self.read()
        assert reply["kind"] == "authenticated" and hmac.compare_digest(reply["hmac"], proof("server:" + value))

    def read(self):
        def exact(n):
            out = bytearray()
            while len(out) < n:
                b = self.io.read(n-len(out))
                if not b:
                    raise EOFError("Runtime pipe closed")
                out.extend(b)
            return out
        n, = struct.unpack("<I", exact(4))
        assert n <= 8 * 1024 * 1024
        return json.loads(exact(n))

    def send(self, msg):
        data = json.dumps(msg).encode()
        self.io.write(struct.pack("<I", len(data)) + data)

    def request(self, method, **params):
        ident = new_id()
        self.send(dict(v=1, id=ident, method=method, params=params))
        while True:
            msg = self.read()
            if msg.get("id") == ident:
                if "error" in msg:
                    raise RuntimeError(f'{method}: {msg["error"]}')
                return msg["result"]


def windows(pid):
    found = {}
    @ctypes.WINFUNCTYPE(wt.BOOL, wt.HWND, wt.LPARAM)
    def visit(hwnd, _):
        owner = wt.DWORD()
        user32.GetWindowThreadProcessId(hwnd, ctypes.byref(owner))
        if owner.value == pid and user32.IsWindowVisible(hwnd):
            title = ctypes.create_unicode_buffer(512)
            user32.GetWindowTextW(hwnd, title, 512)
            found[hwnd] = title.value
        return True
    user32.EnumWindows(visit, 0)
    return found


class Window:
    def __init__(self, proc, hwnd, scratch):
        self.proc, self.hwnd, self.scratch = proc, hwnd, scratch
        self.scale = user32.GetDpiForWindow(hwnd) / 96
        user32.SetWindowPos(hwnd, 0, 0, 0, round(1440*self.scale), round(1020*self.scale), 2|4|16)
        time.sleep(1)

    def capture(self, name=None):
        path = SHOTS / (name + ".png") if name else self.scratch / f"ocr-{self.hwnd}.png"
        subprocess.run([sys.executable, "-I", str(HERE.parent / "shoot.py"), "--capture",
                        str(self.proc.pid), str(self.hwnd), str(path)], check=True)
        return path

    def locate(self, label, *, left=0, right=100000, timeout=12, exact_line=False):
        end = time.monotonic() + timeout
        while time.monotonic() < end:
            path = self.capture()
            # At desktop scale the 12px button labels fall below Windows OCR's preferred height.
            enlarged = path.with_name("ocr-double.png")
            with Image.open(path) as capture:
                capture.resize((capture.width*2, capture.height*2), Image.Resampling.LANCZOS).save(enlarged)
            result = subprocess.check_output(["powershell", "-NoProfile", "-ExecutionPolicy", "Bypass",
                                              "-File", str(HERE / "ocr.ps1"), str(enlarged)])
            lines = json.loads(result)
            for line in lines:
                if exact_line and line["text"].strip().casefold() != label.casefold():
                    continue
                words = [w for w in line["words"] if left*2*self.scale <= w["x"] < right*2*self.scale]
                for i, word in enumerate(words):
                    combined = ""
                    for last in words[i:]:
                        combined += (" " if combined else "") + last["text"]
                        if label.lower() in combined.lower():
                            # Click the matching last word, even when OCR combines neighboring controls in a line.
                            return ((last["x"] + last["w"]/2)/2, (last["y"] + last["h"]/2)/2)
            time.sleep(.2)
        raise AssertionError(f"Missing {label!r}; last capture {path}")

    def click(self, x, y):
        at = (round(y) << 16) | round(x)
        for msg, key in [(0x200,0),(0x201,1),(0x202,0)]:
            user32.PostMessageW(self.hwnd, msg, key, at)
            time.sleep(.06)
        time.sleep(.35)

    def press(self, label, **bounds):
        self.click(*self.locate(label, **bounds))

    def field(self, label, value):
        x, y = self.locate(label, left=250)
        self.click(x, y + 25*self.scale)
        for ch in value:
            user32.PostMessageW(self.hwnd, 0x102, ord(ch), 1)
        time.sleep(.6)


def environment(root, kind):
    home = root / kind
    for part in ("data", "home", "roaming", "local", "tmp", "native", "project", "bin"):
        (home / part).mkdir(parents=True)
    env = {k:v for k,v in os.environ.items() if not k.upper().startswith(("THREADTERM_", "CODEX_", "TT_QA_"))}
    fake = ROOT / "qa/fixtures/fake-codex-machine-tree.cjs"
    node = shutil.which("node")
    assert fake.is_file() and node
    (home/"bin/codex.cmd").write_text(f'@"{node}" "{fake}" %*\n')
    env.update(HOME=str(home/"home"),USERPROFILE=str(home/"home"),APPDATA=str(home/"roaming"),
               LOCALAPPDATA=str(home/"local"),TEMP=str(home/"tmp"),TMP=str(home/"tmp"),
               CODEX_HOME=str(home/"home/.codex"), THREADTERM_NATIVE_DATA=str(home/"native"),
               THREADTERM_V3_PIPE=r"\\.\pipe\tt-native-machines-"+kind+"-"+new_id(),
               THREADTERM_V3_DATA=str(home/"data"), THREADTERM_V3_RUNTIME=str(RUNTIME),
               THREADTERM_QA_REMOTE_BIND="127.0.0.1", THREADTERM_QA_PROVIDER_BIN=str(home/"bin"),
               THREADTERM_QA_TRANSITION_CONTROL=str(home/"tmp"), THREADTERM_QA_TRANSITION_LOG=str(home/"provider.jsonl"),
               THREADTERM_QA_TRANSITION_CWD=str(home/"project"), PATH=os.pathsep.join([str(home/"bin"),str(Path(node).parent),str(Path(os.environ["SystemRoot"])/"System32")]))
    return env


def run(exe, iroh=False):
    global SHOTS
    if iroh:
        SHOTS = SHOTS / "iroh"
    SCRATCH.mkdir(exist_ok=True, parents=True)
    SHOTS.mkdir(exist_ok=True, parents=True)
    scratch = Path(tempfile.mkdtemp(dir=SCRATCH, prefix="run-"))
    print("Isolated run", scratch, flush=True)
    procs, admins, files = [], [], []
    def start(args, env, name):
        log = open(scratch/(name+".log"), "wb")
        files.append(log)
        p = subprocess.Popen([str(a) for a in args], cwd=env["TEMP"], env=env, stdin=subprocess.DEVNULL,
                             stdout=log, stderr=log, creationflags=subprocess.CREATE_NO_WINDOW)
        procs.append(p)
        return p
    def app(env, name):
        proc=start([exe, "--page", "computers"], env, name)
        hwnd=until(name+" window", lambda:next((h for h,t in windows(proc.pid).items() if "ThreadTerm" in t),None))
        return Window(proc,hwnd,scratch)
    try:
        envs={k:environment(scratch,k) for k in ("host","client")}
        conns={}
        for k,env in envs.items():
            start([RUNTIME],env,k+"-runtime")
            conns[k]=admin=Admin(env); admins.append(admin)
            revision=admin.request("runtime.snapshot")["settings"]["revision"]
            admin.request("settings.update", expectedRevision=revision,operationId=new_id(),patch={
                "remoteMachines":{"enabled":k=="host"},"language":"en","theme":"dark","notifications":{"native":False,"island":False}})
        host,client=conns["host"],conns["client"]
        host_project=host.request("project.add",path=str(scratch/"host/project"),name="Host workspace",operationId=new_id())
        client.request("project.add",path=str(scratch/"client/project"),name="Local workspace",operationId=new_id())
        session=host.request("session.create",projectId=host_project["id"],cwd=host_project["path"],provider="shell",mode="terminal",
                             title="Host console",executable="cmd.exe",args=["/D","/Q","/K","echo HOST-CONSOLE-READY"],operationId=new_id())
        if iroh:
            host.request("device.enable",operationId=new_id())
            status=host.request("device.iroh.set",enabled=True,relayUrl=None,operationId=new_id())
            assert status["irohEnabled"], status.get("irohError")
            def iroh_ready():
                current = host.request("device.status")
                if current.get("irohError"):
                    raise RuntimeError(current["irohError"])
                return current.get("irohEndpointId")
            until("host iroh endpoint", iroh_ready, seconds=90)
        host_ui=app(envs["host"],"host-app")
        host_ui.press("Create pairing offer",left=250)
        host_ui.locate("Copy offer",left=250)
        qr=host_ui.capture("01-host-offer")
        offer=zxingcpp.read_barcode(Image.open(qr))
        assert offer and offer.text.startswith("threadterm://pair?data="), "Printed QR must decode"
        payload=offer.text.split("data=",1)[1]
        descriptor=json.loads(base64.urlsafe_b64decode(payload+"==="))
        assert descriptor["v"] == (2 if iroh else 1), "Host did not advertise the requested transport"
        pin=descriptor["tlsFingerprint"].replace(":","").upper()
        code=" ".join([pin[:4],pin[4:8],pin[8:12]])
        ui=app(envs["client"],"client-app")
        ui.press("Enable Computers preview",left=250)
        ui.field("Paste pairing text",offer.text)
        ui.field("Name","Office PC")
        ui.press("Check computer",left=250)
        ui.locate("Compare this code",left=250)
        checked=ui.capture("02-check-computer")
        print("Paired displays use certificate check code",code,checked.name,flush=True)
        ui.press("Add computer",left=250)
        registry=scratch/"client/native/machines.json"
        until("DPAPI registry",lambda:registry.is_file() and json.loads(registry.read_text()))
        assert json.loads(registry.read_text())[0]["pin"]==pin
        ui.locate("Host console",right=245)
        ui.capture("03-machine-tree")
        ui.press("Host console",right=245)
        handle=until("remote window",lambda:next((h for h,t in windows(ui.proc.pid).items() if "Office PC" in t),None))
        remote=Window(ui.proc,handle,scratch)
        remote.locate("Host console",right=245)
        remote.locate("HOST-CONSOLE-READY",left=245)
        remote.click(650*remote.scale,350*remote.scale)
        for ch in "echo LIVE-PEER-OUTPUT":
            user32.PostMessageW(remote.hwnd,0x102,ord(ch),1)
        user32.PostMessageW(remote.hwnd,0x100,13,0x001c0001)
        user32.PostMessageW(remote.hwnd,0x101,13,0xc01c0001)
        remote.locate("LIVE-PEER-OUTPUT",left=245)
        remote.capture("04-remote-session")
        assert session["id"] not in [s["id"] for s in client.request("runtime.snapshot")["sessions"]]
        if not iroh:
            # The project plus opens a picker on the existing remote window.
            _, y = ui.locate("Host workspace",right=245)
            ui.click(228*ui.scale, y)
            remote.locate("New session",left=250)
            remote.locate("Host workspace",left=250)
            remote.capture("06-new-session")
            remote.click(400*remote.scale, 380*remote.scale)
            _, y = ui.locate("Office PC",right=245)
            ui.click(226*ui.scale,y)
            ui.press("Add project",right=245)
            directory=scratch/"host/second-project"
            directory.mkdir()
            remote.field("Folder path on this computer",str(directory))
            remote.press("Add",left=250,exact_line=True)
            until("project added on host",lambda:any(Path(p["path"])==directory for p in host.request("runtime.snapshot")["projects"]))
            assert not any(Path(p["path"])==directory for p in client.request("runtime.snapshot")["projects"])
            ui.locate("second-project",right=245)
            ui.capture("07-host-project-added")
        ui.press("Remove",left=250)
        until("computer removed",lambda:json.loads(registry.read_text())==[] and handle not in windows(ui.proc.pid))
        assert any(d["profile"]=="desktop" for d in host.request("device.list"))
        ui.locate("Computer removed",left=250)
        ui.capture("05-removed")
        host_ui.press("Remove",left=250)
        until("paired device revoked",lambda:any(d.get("revokedAt") for d in host.request("device.list")))
        print("PASS QR, pinned pairing, registry, machine tree, remote terminal and removal",flush=True)
    finally:
        for a in admins:
            a.io.close()
        for p in reversed(procs):
            if p.poll() is None:
                p.terminate()
                p.wait(timeout=15)
        for log in files:
            log.close()


if __name__=="__main__":
    run(Path(sys.argv[1]).resolve(strict=True), "--iroh" in sys.argv[2:])
