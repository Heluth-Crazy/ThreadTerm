"""Builds a portable folder and zip of the native app: ThreadTerm.exe (the GPUI app) and runtime/ (the runtime, its MCP
helper, the Claude SDK worker and CLI, ConPTY, and node.exe for the Claude worker), plus a launcher that keeps the trial's
data and runtime apart from an installed desktop ThreadTerm.

Usage: python -I package.py --runtime-from <dir with threadterm-v3-runtime.exe ...> --out <dir> [--node <node.exe>] [--no-build]
                             [--target-dir <cargo target dir>] [--vcruntime <dir with vcruntime140.dll>]

--target-dir builds elsewhere than gpui-proto/target (a running copy of the app locks the exe there).
--vcruntime: the app and the runtime link the VC++ runtime dynamically; its two DLLs go beside them (app-local
deployment) so a computer without the VC++ Redistributable still starts them. Default: the newest x64 CRT folder of a
Visual Studio install.

The runtime files come from a runtime folder (`gpui-run/runtime-*`) or a desktop package's resources/runtime folder.
"""
import argparse
import datetime
import glob
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import zipfile

here = os.path.dirname(os.path.abspath(__file__))
parser = argparse.ArgumentParser()
parser.add_argument("--runtime-from", required=True)
parser.add_argument("--out", required=True)
parser.add_argument("--node")
parser.add_argument("--no-build", action="store_true")
parser.add_argument("--target-dir")
parser.add_argument("--vcruntime")
args = parser.parse_args()
target = os.path.abspath(args.target_dir) if args.target_dir else os.path.join(here, "gpui-proto", "target")
VC_DLLS = ("vcruntime140.dll", "vcruntime140_1.dll")


def find_vcruntime():
    if args.vcruntime:
        return args.vcruntime
    found = []
    for base in (r"C:\Program Files\Microsoft Visual Studio", r"C:\Program Files (x86)\Microsoft Visual Studio"):
        found += glob.glob(os.path.join(base, "*", "*", "VC", "Redist", "MSVC", "*", "x64", "Microsoft.VC14*.CRT"))
    found = [d for d in found if all(os.path.isfile(os.path.join(d, dll)) for dll in VC_DLLS)]
    version = lambda d: [int(part) for part in re.findall(r"\d+", d.split(os.sep + "MSVC" + os.sep)[1].split(os.sep)[0])]
    return max(found, key=version) if found else None


def contract():
    text = open(os.path.join(here, "threadterm-protocol", "src", "lib.rs"), encoding="utf-8").read()
    return int(re.search(r"PROTOCOL_CONTRACT: u32 = (\d+);", text).group(1))


def schema():
    text = open(os.path.join(here, "..", "runtime", "src", "schema.rs"), encoding="utf-8").read()
    pick = lambda name: int(re.search(rf"{name}: u32 = (\d+);", text).group(1))
    return pick("MAIN_VERSION"), pick("LEDGER_VERSION")


vcruntime = find_vcruntime()
if not vcruntime:
    sys.exit("no VC++ runtime folder (vcruntime140.dll, vcruntime140_1.dll); pass --vcruntime")

if not args.no_build:
    env = dict(os.environ, CARGO_BUILD_JOBS="1")
    if args.target_dir:
        env["CARGO_TARGET_DIR"] = target
    subprocess.run(["cargo", "build", "--release", "-p", "threadterm-gpui-proto"], cwd=here, env=env, check=True)

git = lambda *a: subprocess.run(["git", *a], cwd=here, capture_output=True, text=True).stdout.strip()
sha = git("rev-parse", "--short=8", "HEAD") or "unknown"
stamp = datetime.date.today().strftime("%Y%m%d")
name = f"ThreadTerm-native-{stamp}-{sha}"
root = os.path.join(args.out, name)
app = os.path.join(root, "ThreadTerm")
if os.path.exists(root) or os.path.exists(root + ".zip"):
    sys.exit(f"{root} exists; remove it first")
os.makedirs(os.path.join(app, "runtime"))
shutil.copy2(os.path.join(target, "release", "threadterm-gpui-proto.exe"), os.path.join(app, "ThreadTerm.exe"))
for entry in os.listdir(args.runtime_from):
    source = os.path.join(args.runtime_from, entry)
    destination = os.path.join(app, "runtime", entry)
    (shutil.copytree if os.path.isdir(source) else shutil.copy2)(source, destination)
node = args.node or (None if os.path.isfile(os.path.join(app, "runtime", "node.exe")) else shutil.which("node"))
if node:
    shutil.copy2(node, os.path.join(app, "runtime", "node.exe"))
elif not os.path.isfile(os.path.join(app, "runtime", "node.exe")):
    print("warning: no node.exe; the Claude agent will need Node on PATH")
for folder in (app, os.path.join(app, "runtime")):
    for dll in VC_DLLS:
        shutil.copy2(os.path.join(vcruntime, dll), os.path.join(folder, dll))

main_version, ledger_version = schema()
wire = contract()
TRIAL_DATA = r"%LOCALAPPDATA%\ThreadTermNativeTrial"
# ASCII only: cmd reads the file in the console code page.
with open(os.path.join(root, "Start ThreadTerm.cmd"), "w", encoding="ascii", newline="\r\n") as f:
    f.write(
        "@echo off\n"
        "rem ThreadTerm native trial. Its own data folder and runtime pipe keep it apart from an installed desktop\n"
        "rem ThreadTerm (main): both can run at the same time and neither changes the other's data.\n"
        f'set "THREADTERM_V3_DATA={TRIAL_DATA}"\n'
        'set "THREADTERM_V3_PIPE=\\\\.\\pipe\\threadterm-native-trial-%USERNAME%"\n'
        'start "" "%~dp0ThreadTerm\\ThreadTerm.exe"\n'
    )
# UTF-8 with a BOM so Notepad on older Windows 10 shows the Chinese text.
with open(os.path.join(root, "README.txt"), "w", encoding="utf-8-sig", newline="\r\n") as f:
    f.write(
        f"ThreadTerm 原生界面版（试用）\n提交 {sha}，构建日期 {stamp}，wire contract {wire}。\n\n"
        "【启动】\n"
        "解压后双击「Start ThreadTerm.cmd」。\n"
        f"数据放在 {TRIAL_DATA}，与这台电脑上已装的桌面版（main 分支）完全分开：两者可以同时打开，互不改动对方的数据。"
        "试用版看不到桌面版里的会话。\n\n"
        "【系统要求】\n"
        "- Windows 10 1903 或更新版本（64 位），或 Windows 11。\n"
        "- Microsoft Edge WebView2 运行时：Windows 11 自带，多数 Windows 10 也已装。如果聊天区一直空白，请安装：\n"
        "  https://go.microsoft.com/fwlink/p/?LinkId=2124703\n"
        "- VC++ 运行库已随附，不用另装。\n"
        "- 智能体（Codex、Claude Code、Kimi 等）需要在这台电脑上各自安装并登录，和桌面版一样。\n"
        "- Git 相关功能需要电脑上装有 Git。\n\n"
        "【改用桌面版的数据（可选，不推荐试用时这样做）】\n"
        "1. 关闭桌面版，并在任务管理器里结束 threadterm-v3-runtime.exe（桌面版留在后台的运行时）。"
        "否则本程序会连上那个旧运行时，新功能用不了。\n"
        "2. 备份 %LOCALAPPDATA%\\ThreadTermV3 整个文件夹。\n"
        "3. 直接运行 ThreadTerm\\ThreadTerm.exe（不要用 Start ThreadTerm.cmd）。\n"
        f"首次启动会把主数据库升级到 schema {main_version}（桌面版仍能打开），把用量账本升级到版本 {ledger_version}"
        "（桌面版的用量页面之后打不开）。再开桌面版时，它会提示运行时版本不同并给出重启选项。"
        "要恢复，关闭两边后把备份的文件夹放回去。\n\n"
        "【删除】\n"
        f"删除解压出来的文件夹，以及 {TRIAL_DATA} 和 %LOCALAPPDATA%\\ThreadTermNative（界面设置）。"
        "删除前先关闭程序，并在任务管理器里结束 threadterm-v3-runtime.exe。\n"
    )

archive = root + ".zip"
with zipfile.ZipFile(archive, "w", zipfile.ZIP_DEFLATED, compresslevel=6) as zf:
    for folder, _, files in os.walk(root):
        for file in files:
            path = os.path.join(folder, file)
            zf.write(path, os.path.relpath(path, args.out))


def digest(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for block in iter(lambda: f.read(1 << 20), b""):
            h.update(block)
    return h.hexdigest()


size = lambda path: sum(os.path.getsize(os.path.join(d, f)) for d, _, fs in os.walk(path) for f in fs)
info = {
    "commit": git("rev-parse", "HEAD"),
    "branch": git("branch", "--show-current"),
    "contract": wire,
    "schemaVersions": {"mainDatabase": main_version, "usageLedger": ledger_version},
    "buildDate": datetime.date.today().isoformat(),
    "package": os.path.basename(archive),
    "trialData": TRIAL_DATA,
    "vcruntime": vcruntime,
    "sizes": {
        "zipBytes": os.path.getsize(archive),
        "unpackedBytes": size(root),
        "nativeExecutableBytes": os.path.getsize(os.path.join(app, "ThreadTerm.exe")),
        "runtimeExecutableBytes": os.path.getsize(os.path.join(app, "runtime", "threadterm-v3-runtime.exe")),
    },
    "sha256": {
        os.path.basename(archive): digest(archive),
        "ThreadTerm.exe": digest(os.path.join(app, "ThreadTerm.exe")),
        "runtime/threadterm-v3-runtime.exe": digest(os.path.join(app, "runtime", "threadterm-v3-runtime.exe")),
    },
}
with open(root + ".release-info.json", "w", encoding="utf-8") as f:
    json.dump(info, f, ensure_ascii=False, indent=2)
with open(os.path.join(args.out, "SHA256SUMS.txt"), "a", encoding="utf-8") as f:
    f.write(f"{info['sha256'][os.path.basename(archive)]}  {os.path.basename(archive)}\n")

print(f"{root}: {size(root) / 2**20:.0f} MB unpacked, zip {os.path.getsize(archive) / 2**20:.0f} MB")
print(f"  ThreadTerm.exe {os.path.getsize(os.path.join(app, 'ThreadTerm.exe')) / 2**20:.1f} MB; VC++ runtime from {vcruntime}")
for entry in sorted(os.listdir(os.path.join(app, "runtime"))):
    path = os.path.join(app, "runtime", entry)
    print(f"  runtime/{entry} {(size(path) if os.path.isdir(path) else os.path.getsize(path)) / 2**20:.1f} MB")
