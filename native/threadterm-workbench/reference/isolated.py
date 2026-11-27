"""Launch a private runtime and scratch repository. All processes and files belong to this run.

python -I reference/isolated.py [--ui <workbench-demo.exe>]
"""
import argparse
import contextlib
import hashlib
import hmac
import json
import os
from pathlib import Path
import struct
import subprocess
import tempfile
import time
import uuid

from PIL import Image, ImageDraw

ROOT = Path("D:/project/ThreadTerm/tt-qa-temp/gpui-workbench")
RUNTIME = Path("D:/project/ThreadTerm/ThreadTerm-v3/runtime/target/release/threadterm-v3-runtime.exe")


class Runtime:
    def __init__(self, pipe, key):
        self.io = open(pipe + "-control", "r+b", buffering=0)
        challenge = self.receive()
        assert challenge["contract"] in (21, 22)
        client = "workbench-qa-" + uuid.uuid4().hex
        nonce = challenge["nonce"]

        def proof(message):
            return hmac.new(key.encode(), message.encode(), hashlib.sha256).hexdigest()

        self.send({"kind": "auth", "clientId": client, "protocol": 1, "contract": challenge["contract"],
                   "nonce": nonce, "hmac": proof(f"1:{client}:{nonce}")})
        reply = self.receive()
        assert reply["kind"] == "authenticated" and reply["principal"] == client
        assert hmac.compare_digest(reply["hmac"], proof(f"server:1:{client}:{nonce}"))

    def send(self, value):
        data = json.dumps(value).encode()
        self.io.write(struct.pack("<I", len(data)) + data)

    def receive(self):
        def read(n):
            data = bytearray()
            while len(data) < n:
                chunk = self.io.read(n - len(data))
                if not chunk:
                    raise EOFError("runtime disconnected")
                data.extend(chunk)
            return data
        size, = struct.unpack("<I", read(4))
        return json.loads(read(size))

    def call(self, method, args, mutate=False):
        if mutate:
            args = {**args, "operationId": str(uuid.uuid4())}
        idx = uuid.uuid4().hex
        self.send({"v": 1, "id": idx, "method": method, "params": args})
        while True:
            reply = self.receive()
            if reply.get("id") == idx:
                if "error" in reply:
                    raise RuntimeError(f"{method}: {reply['error']}")
                return reply["result"]


def setup(repo, env):
    def git(*args):
        return subprocess.check_output(["git", "-C", repo, *args], env=env, encoding="utf-8").strip()
    git("init", "-b", "main")
    git("config", "user.name", "Workbench QA")
    git("config", "user.email", "workbench@localhost")
    git("config", "core.autocrlf", "false")
    (repo / "src").mkdir()
    (repo / "src/main.rs").write_bytes(b'fn main() {\n    println!("Hello, workbench");\n}\n')
    (repo / "README.md").write_bytes(b"# Workbench\n\nNative project explorer and editor.\n")
    (repo / "settings.json").write_bytes(b'{\n  "language": "en",\n  "theme": "dark"\n}\n')
    (repo / "large.txt").write_bytes(b"read-only page\n" * 76000)
    (repo / "binary.dat").write_bytes(bytes(range(256)))
    image = Image.new("RGB", (240, 150), "#1e1e1e")
    draw = ImageDraw.Draw(image)
    for i, color in enumerate(["#0a84ff", "#30d158", "#ff9f0a", "#ff453a"]):
        draw.rounded_rectangle((16 + 54*i, 36, 57 + 54*i, 113), radius=13, fill=color)
    image.save(repo / "palette.png")
    git("add", ".")
    git("commit", "-m", "Initial workbench fixture")
    git("branch", "feature/native-panel")
    return git


def exercise(r, repo, git, project):
    def call(method, mutate=False, **args):
        return r.call(method, {"projectId": project, **args}, mutate)
    assert "src" in [e["name"] for e in call("filesystem.list", path="")]
    assert call("filesystem.list", path="src")[0]["path"] == "src/main.rs"
    path = "src/main.rs"
    doc = call("filesystem.read", path=path)
    edited = doc["content"].replace("Hello, workbench", "Hello, native workbench")
    saved = call("filesystem.write", True, path=path, content=edited, expectedFingerprint=doc["fingerprint"])
    assert saved["fingerprint"] != doc["fingerprint"] and (repo / path).read_text() == edited
    def refused(fn, expected):
        try:
            fn()
        except RuntimeError as error:
            assert expected in str(error), error
        else:
            raise AssertionError(f"expected {expected}")
    refused(lambda: call("filesystem.write", True, path=path, content="stale", expectedFingerprint=doc["fingerprint"]), "file_conflict")
    refused(lambda: call("filesystem.read", path="binary.dat"), "binary_file")
    refused(lambda: call("filesystem.read", path="large.txt"), "file_too_large")
    page = call("filesystem.readWindow", path="large.txt", offset=0, maxBytes=262144)
    assert call("filesystem.readWindow", path="large.txt", offset=page["end"], changeToken=page["changeToken"])["start"] > 0
    assert call("filesystem.image", path="palette.png")["mime"] == "image/png"
    result = call("filesystem.search", query="native", regex=False, caseSensitive=True, wholeWord=True, include="*.rs", exclude="*.md")
    assert result["files"][0]["matches"][0]["line"] == 2
    assert call("git.status")["changes"][0]["path"] == path
    assert call("git.diff", path=path, staged=False)["newText"] == edited
    call("git.stage", True, paths=[path])
    assert call("git.diff", path=path, staged=True)["newText"] == edited
    call("git.unstage", True, paths=[path])
    snap = call("git.fingerprints", paths=[path])
    (repo / path).write_text(edited + "// concurrent edit\n", encoding="utf-8")
    def discard(snap):
        return call("git.discard", True, paths=[path], expectedFingerprints=snap["fingerprints"], expectedIndexFingerprints=snap["indexFingerprints"])
    refused(lambda: discard(snap), "file_conflict")
    discard(call("git.fingerprints", paths=[path]))
    assert (repo / path).read_text() == doc["content"]
    (repo / path).write_bytes(edited.encode())
    call("git.stage", True, paths=[path])
    call("git.commit", True, message="Exercise native workbench")
    assert git("log", "-1", "--format=%s") == "Exercise native workbench"
    assert len(call("git.branches")["branches"]) == 2
    call("git.checkout", True, branch="feature/native-panel")
    assert git("branch", "--show-current") == "feature/native-panel"
    call("git.checkout", True, branch="main")
    session = r.call("session.create", {"projectId": project, "cwd": str(repo), "provider": "shell", "mode": "terminal", "title": "Workbench QA", "executable": os.environ["COMSPEC"], "args": ["/d", "/c", "exit", "0"]}, True)
    checkpoint = r.call("review.checkpoint", {"sessionId": session["id"], "kind": "manual"}, True)
    assert checkpoint["status"] == "ready", checkpoint
    (repo / path).write_bytes(edited.replace("native workbench", "ThreadTerm workbench").encode())
    (repo / "README.md").write_bytes(b"# Workbench\n\nBrowse, edit and review the native workbench.\n")
    call("git.stage", True, paths=["README.md"])
    (repo / "notes.md").write_bytes(b"Review the workbench changes.\n")
    args = {"sessionId": session["id"], "from": checkpoint["id"]}
    assert path in [f["path"] for f in r.call("review.changes", args)["files"]]
    assert "ThreadTerm workbench" in r.call("review.diff", {**args, "path": path})["newText"]
    print("PASS isolated filesystem, search, Git, stale writes/discards, branches and checkpoint review", flush=True)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--ui", type=Path)
    args = parser.parse_args()
    ROOT.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="run-", dir=ROOT, ignore_cleanup_errors=False) as tmp:
        base = Path(tmp)
        data, home, temp, repo = (base / p for p in ("data", "home", "tmp", "repo"))
        for folder in (data, home, temp, repo):
            folder.mkdir()
        pipe = r"\\.\pipe\tt-gpui-workbench-" + uuid.uuid4().hex
        env = dict(os.environ, THREADTERM_V3_PIPE=pipe, THREADTERM_V3_DATA=str(data), HOME=str(home), USERPROFILE=str(home), TEMP=str(temp), TMP=str(temp), APPDATA=str(home), LOCALAPPDATA=str(home), GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=str(home / ".gitconfig"))
        git = setup(repo, env)
        with (base / "runtime.log").open("wb") as log:
            proc = subprocess.Popen([RUNTIME], cwd=base, env=env, stdout=log, stderr=log, creationflags=subprocess.CREATE_NO_WINDOW)
            try:
                for _ in range(150):
                    if proc.poll() is not None:
                        raise RuntimeError((base / "runtime.log").read_text(errors="replace"))
                    try:
                        client = Runtime(pipe, (data / "runtime.credential").read_text().strip())
                        break
                    except (FileNotFoundError, PermissionError):
                        time.sleep(.1)
                else:
                    raise TimeoutError("isolated runtime startup")
                with contextlib.closing(client.io):
                    try:
                        project = client.call("project.add", {"path": str(repo), "name": "Native Workbench"}, True)["id"]
                        exercise(client, repo, git, project)
                        if args.ui:
                            import runpy
                            ui = runpy.run_path(str(Path(__file__).with_name("windows_ui.py")))
                            ui["exercise_ui"](args.ui.resolve(), project, env, repo, git, client)
                    finally:
                        with contextlib.suppress(OSError, EOFError, RuntimeError, subprocess.TimeoutExpired):
                            client.call("runtime.shutdown", {}, True)
                            proc.wait(5)
            finally:
                if proc.poll() is None:
                    proc.terminate()
                    proc.wait(15)


if __name__ == "__main__":
    main()
