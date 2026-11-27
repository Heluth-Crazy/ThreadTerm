"""Exercise group chat through the GPUI window, using the isolated release runtime and offline ACP fixture.

Run with python -I native/gpui-proto/reference/group/exercise.py after building the GPUI binary.
"""
import argparse
import contextlib
import ctypes
import json
import os
from pathlib import Path
import runpy
import shutil
import stat
import subprocess
import tempfile
import time
import uuid

from PIL import Image

HERE = Path(__file__).resolve().parent
NATIVE = HERE.parents[2]
ROOT = NATIVE.parent
BASE = Path("D:/project/ThreadTerm/tt-qa-temp/gpui-group")
RUNTIME = Path("D:/project/ThreadTerm/ThreadTerm-v3/runtime/target/release/threadterm-v3-runtime.exe")
EXE = NATIVE / "gpui-proto/target/debug/threadterm-gpui-proto.exe"
SHOTS = NATIVE / "gpui-proto/shots/group"
HELPERS = NATIVE / "threadterm-workbench/reference"
Runtime = runpy.run_path(str(HELPERS / "isolated.py"))["Runtime"]
ui = runpy.run_path(str(HELPERS / "windows_ui.py"))
capture = runpy.run_path(str(HERE.parent / "shoot.py"))["capture"]
wait = ui["wait_for"]


def environment(base):
    home, temp, data, repo, bin_dir = (base / part for part in ("home", "tmp", "data", "workspace", "bin"))
    plugin = base / "plugins/group-qa"
    for path in (home, temp, data, repo, bin_dir, plugin):
        path.mkdir(parents=True)
    node = Path(shutil.which("node")).resolve()
    git = Path(shutil.which("git")).resolve()
    fixture = ROOT / "qa/fixtures/fake-group-chat.cjs"
    agents = [{"id": f"group-qa-{suffix}", "name": f"Group fixture {suffix}", "command": "node",
               "args": [str(fixture)], "versionArgs": ["--version"], "chat": {"protocol": "acp", "args": ["--acp"]}}
              for suffix in ("a", "b")]
    (plugin / "threadterm-plugin.json").write_text(json.dumps({
        "schemaVersion": 1, "id": "group-qa", "name": "Group QA", "version": "0.0.0",
        "publisher": "ThreadTerm QA", "description": "Offline deterministic Group fixture.",
        "contributes": {"agents": agents}
    }), encoding="utf-8")
    pipe = r"\\.\pipe\tt-gpui-group-" + uuid.uuid4().hex
    env = {k: v for k, v in os.environ.items() if not k.upper().startswith(("THREADTERM_", "CLAUDE", "CODEX_", "OPENAI_", "ANTHROPIC_")) and k.upper() != "PATH"}
    env.update(HOME=str(home), USERPROFILE=str(home), TEMP=str(temp), TMP=str(temp), LOCALAPPDATA=str(home),
               APPDATA=str(home), CODEX_HOME=str(home / ".codex"), THREADTERM_V3_DATA=str(data),
               THREADTERM_V3_USER_DATA=str(home / "profile"), THREADTERM_V3_PIPE=pipe, THREADTERM_V3_RUNTIME=str(RUNTIME),
               THREADTERM_QA_PROVIDER_BIN=str(bin_dir), THREADTERM_V3_PLUGIN_DIRS=str(plugin.parent),
               THREADTERM_QA_GROUP_EVENTS=str(base / "provider.jsonl"), GIT_CONFIG_GLOBAL=str(home / ".gitconfig"),
               GIT_CONFIG_NOSYSTEM="1", PATH=os.pathsep.join(map(str, (bin_dir, node.parent, git.parent, Path(os.environ["SystemRoot"]) / "System32"))))
    subprocess.run([git, "init", "-q", "-b", "main"], cwd=repo, env=env, check=True)
    (repo / "README.md").write_text("# Group chat QA\n", encoding="utf-8")
    return env, data, repo, pipe


def exercise(client, env, base, executable):
    def rpc(method, **params):
        return client.call(method, params)
    def write(method, **params):
        return client.call(method, params, True)

    repo = base / "workspace"
    project = write("project.add", path=str(repo), name="Group QA")
    assert any(p["id"] == "group-qa" for p in rpc("plugin.list")["plugins"])
    write("plugin.setEnabled", pluginId="group-qa", enabled=True)
    checks = rpc("group.prerequisites", cwd=str(repo), providers=["group-qa-a", "group-qa-b"])
    assert all(p["usable"] for p in checks["providers"]), checks
    write("settings.update", expectedRevision=rpc("runtime.snapshot")["settings"]["revision"],
          patch={"language": "en", "theme": "light", "notifications": {"island": False, "native": False, "sound": False}})
    # A seeded Chat verifies that the first seat reuses its existing session.
    draft_folder = repo / "drafts"
    draft_folder.mkdir()
    seed = write("session.create", projectId=project["id"], cwd=str(draft_folder), provider="group-qa-a", mode="chat", title="Design review")
    log = base / "ui.log"
    with log.open("wb") as output:
        proc = subprocess.Popen([executable, "--session", seed["id"]], cwd=repo, env=env, stdout=output, stderr=output)
        try:
            hwnd = wait(lambda: ui["find_window"](proc.pid), "native window", 30)
            app = ui["Window"](hwnd)
            ctypes.windll.user32.SetWindowPos(hwnd, 0, 0, 0, 1440, 900, 2 | 4)
            def click(id):
                print("Click", id, flush=True)
                app.click(id=id)
            def type_in(id, text):
                click(id)
                app.type(text)
            def shot(name):
                SHOTS.mkdir(parents=True, exist_ok=True)
                path = SHOTS / (name + ".png")
                capture(hwnd, str(path))
                with Image.open(path) as image:
                    assert len(image.resize((80, 80)).getcolors(6400)) > 12, "blank capture"
                return path
            def choose(i, suffix):
                click(f"provider-{i}")
                click(f"choice-{i}-group-qa-{suffix}")

            # Both entrances lead to the same prerequisite-checked form.
            click("new-tab")
            click("new-group")
            choose(0, "a")
            shot("create")
            click("cancel-form")
            click("start-group")
            type_in("group-title", "Design room")
            type_in("handle-0", "writer")
            click("add-seat")
            choose(1, "b")
            type_in("handle-1", "reviewer")
            click("submit-form")
            group = wait(lambda: next(iter(rpc("group.list")), None), "group created")
            gid = group["id"]
            read = lambda: rpc("group.read", id=gid)
            assert read()["members"][0]["sessionId"] == seed["id"]
            assert [m["provider"] for m in read()["members"]] == ["group-qa-a", "group-qa-b"]
            assert read()["title"] == "Design room"

            type_in("group-message", "@writer prepare a page")
            click("send")
            reply = wait(lambda: next((m for m in read()["messages"] if m["author"] == "member" and m.get("outputs", {}).get("files")), None), "offline reply", 35)
            assert reply["handle"] == "writer" and reply["outputs"]["files"]
            trace = [json.loads(line) for line in (base / "provider.jsonl").read_text(encoding="utf-8").splitlines()]
            assert [row["handle"] for row in trace if "@writer prepare a page" in row["text"]] == ["writer"]
            assert [d["handle"] for d in next(m for m in read()["messages"] if m["author"] == "user")["deliveries"]] == ["writer"]
            wait(lambda: any(n["id"] == "file-" + reply["id"] + "-0" for n in app.layout()), "reply arrived in the open room")
            shot("live-reply")
            # A just-created member remains "starting" until its first Chat turn.
            # Use the later mention as an explicit reference, then edit the idle member.
            type_in("group-message", "@reviewer critique @writer page")
            click("send")
            def second_reply():
                g = read()
                prompt = next((m for m in g["messages"] if m["body"] == "@reviewer critique @writer page"), None)
                if prompt and prompt["deliveries"][0]["state"] == "replied":
                    return prompt
            prompt = wait(second_reply, "referenced delivery", 35)
            assert prompt["references"][0]["messageId"] == reply["id"]
            reviewer = read()["members"][1]["sessionId"]
            click("edit-" + reviewer)
            click("handle-0")
            ctypes.windll.user32.PostMessageW(hwnd, 0x100, 0x23, 1)  # End
            ctypes.windll.user32.PostMessageW(hwnd, 0x101, 0x23, 1)
            app.type("-two")
            click("mode-0")
            shot("edit-member")
            click("submit-form")
            wait(lambda: read()["members"][1]["mode"] == "read_only", "member update")
            assert read()["members"][1]["handle"] == "reviewer-two"
            click("add-agent")
            choose(0, "b")
            type_in("handle-0", "editor")
            click("submit-form")
            editor = wait(lambda: next((m for m in read()["members"] if m["handle"] == "editor"), None), "member add")
            click("edit-" + editor["sessionId"])
            click("remove-member")
            wait(lambda: len(read()["members"]) == 2, "member remove")
            click("group-name")
            click("rename-input")
            ctypes.windll.user32.PostMessageW(hwnd, 0x100, 0x23, 1)  # End
            ctypes.windll.user32.PostMessageW(hwnd, 0x101, 0x23, 1)
            app.type(" updated")
            click("save-name")
            wait(lambda: "updated" in read()["title"], "rename")

            # First force a failed delivery. The fixture succeeds on its explicit resend.
            type_in("group-message", "@reviewer-two fail once")
            click("send")
            def delivery(state):
                for m in reversed(read()["messages"]):
                    if any(d["state"] == state for d in m.get("deliveries", [])):
                        return m
            failed = wait(lambda: delivery("failed"), "failure", 25)
            click(f"action-{failed['id']}-{reviewer}")
            wait(lambda: next((m for m in read()["messages"] if m.get("replyTo") == failed["id"]), None), "resend reply", 35)
            type_in("group-message", "@writer busy review")
            click("send")
            working = wait(lambda: delivery("working"), "working delivery")
            click(f"action-{working['id']}-{seed['id']}")
            wait(lambda: delivery("stopped"), "stop")
            click("group-more")
            click("archive")
            wait(lambda: read().get("archived"), "archive")
            assert all(g["id"] != gid for g in rpc("group.list"))
            shot("archived")
            click("group-more")
            click("archive")
            wait(lambda: not read().get("archived"), "restore")
            click("command-search")
            click("cmd-group:" + gid)
            wait(lambda: any(n["id"] == "group-message" for n in app.layout()), "palette opens group")
            click("inbox")
            click("inbox-filter-all")
            notice = next(item for item in rpc("runtime.snapshot")["inbox"] if item["sessionId"] in (reviewer, seed["id"]))
            click("inbox-" + notice["id"])
            wait(lambda: any(n["id"] == "group-message" for n in app.layout()), "inbox opens group")
            click("inbox")
            click("group-row-" + gid)
            wait(lambda: any(n["id"] == "group-message" for n in app.layout()), "catalog opens group")
            write("settings.update", expectedRevision=rpc("runtime.snapshot")["settings"]["revision"],
                  patch={"theme": "dark", "language": "zh-CN"})
            wait(lambda: any(n["id"] == "add-agent" and "添加智能体" in n["name"] for n in app.layout()), "Chinese group controls")
            shot("room-dark-zh")
            latest = next(m for m in reversed(read()["messages"]) if m["author"] == "member" and m.get("outputs", {}).get("files"))
            click("file-" + latest["id"] + "-0")
            resolved = rpc("filesystem.resolve", sessionId=reviewer, path=latest["outputs"]["files"][0])
            assert resolved["path"].startswith("drafts/"), resolved
            wait(lambda: any(n["name"] == "保存" for n in app.layout()), "group subfolder file opens in workbench")
            shot("output-file")
            print("PASS creation paths, live reply, targeting, outputs, members, rename, resend, stop, archive/restore, palette, inbox, catalog, Chinese dark theme, subfolder output in workbench", flush=True)
        except BaseException:
            if proc.poll() is None and "hwnd" in locals():
                capture(hwnd, str(base / "failure.png"))
            print(log.read_text(encoding="utf-8", errors="replace")[-5000:], flush=True)
            raise
        finally:
            if proc.poll() is None:
                proc.terminate()
            proc.wait(10)


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--exe", type=Path, default=EXE)
    executable=parser.parse_args().exe.resolve(strict=True)
    BASE.mkdir(parents=True, exist_ok=True)
    base = Path(tempfile.mkdtemp(prefix="run-", dir=BASE))
    print("Isolated QA workspace", base, flush=True)
    env, data, repo, pipe = environment(base)
    with (base / "runtime.log").open("wb") as log:
        proc = subprocess.Popen([RUNTIME], cwd=repo, env=env, stdout=log, stderr=log, creationflags=subprocess.CREATE_NO_WINDOW)
        try:
            def connect():
                if proc.poll() is not None:
                    raise RuntimeError("runtime exited")
                try:
                    return Runtime(pipe, (data / "runtime.credential").read_text().strip())
                except (FileNotFoundError, PermissionError):
                    return None
            client = wait(connect, "private control pipe", 30)
            with contextlib.closing(client.io):
                try:
                    exercise(client, env, base, executable)
                finally:
                    with contextlib.suppress(EOFError, OSError, RuntimeError, subprocess.TimeoutExpired):
                        client.call("runtime.shutdown", {}, True)
                        proc.wait(5)
        finally:
            if proc.poll() is None:
                proc.terminate()
            proc.wait(10)
    assert base.resolve().parent == BASE.resolve() and base.name.startswith("run-")
    def remove_readonly(action, path, error):
        if not isinstance(error[1], PermissionError):
            raise error[1]
        os.chmod(path, stat.S_IWRITE)
        action(path)
    shutil.rmtree(base, onerror=remove_readonly)


if __name__ == "__main__":
    main()
