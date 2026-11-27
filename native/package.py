"""Builds a portable folder and zip of the native app: ThreadTerm.exe (the GPUI app) and runtime/ (the runtime, its MCP
helper, the Claude SDK worker and CLI, ConPTY, and node.exe for the Claude worker).

Usage: python -I package.py --runtime-from <dir with threadterm-v3-runtime.exe ...> --out <dir> [--node <node.exe>] [--no-build]
                             [--target-dir <cargo target dir>]

--target-dir builds elsewhere than gpui-proto/target (a running copy of the app locks the exe there).

The runtime files come from a desktop package's resources/runtime folder (the runtime does not change with the UI).
"""
import argparse
import datetime
import os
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
args = parser.parse_args()
target = os.path.abspath(args.target_dir) if args.target_dir else os.path.join(here, "gpui-proto", "target")

if not args.no_build:
    env = dict(os.environ, CARGO_BUILD_JOBS="1")
    if args.target_dir:
        env["CARGO_TARGET_DIR"] = target
    subprocess.run(["cargo", "build", "--release", "-p", "threadterm-gpui-proto"], cwd=here, env=env, check=True)

sha = subprocess.run(["git", "rev-parse", "--short=8", "HEAD"], cwd=here, capture_output=True, text=True).stdout.strip() or "unknown"
stamp = datetime.date.today().strftime("%Y%m%d")
name = f"ThreadTerm-native-{stamp}-{sha}"
root = os.path.join(args.out, name)
app = os.path.join(root, "ThreadTerm")
if os.path.exists(root):
    sys.exit(f"{root} exists; remove it first")
os.makedirs(os.path.join(app, "runtime"))
shutil.copy2(os.path.join(target, "release", "threadterm-gpui-proto.exe"), os.path.join(app, "ThreadTerm.exe"))
for entry in os.listdir(args.runtime_from):
    source = os.path.join(args.runtime_from, entry)
    target = os.path.join(app, "runtime", entry)
    (shutil.copytree if os.path.isdir(source) else shutil.copy2)(source, target)
node = args.node or shutil.which("node")
if node:
    shutil.copy2(node, os.path.join(app, "runtime", "node.exe"))
else:
    print("warning: no node.exe; the Claude agent will need Node on PATH")
with open(os.path.join(root, "README.txt"), "w", encoding="utf-8") as f:
    f.write(f"ThreadTerm (native UI) {sha}, built {stamp}.\n\n"
            "Run ThreadTerm\\ThreadTerm.exe. It connects to the runtime that is running (the desktop app's, if it is\n"
            "open) and starts the one in ThreadTerm\\runtime when none runs. It uses the same data as the desktop app\n"
            "(%LOCALAPPDATA%\\ThreadTermV3), so both can be used side by side.\n\n"
            "The bundled runtime is the desktop package's. Chrome page comments and agent browser tools need the\n"
            "contract-22 runtime of proto/chrome-bridge (native/chrome-extension and native/chrome-host in the repo);\n"
            "until that reaches main they can be tried with the isolated fixture described in its notes.\n"
            "Computers paired in the desktop app must be paired again here (credentials are stored with Windows DPAPI).\n")
archive = root + ".zip"
with zipfile.ZipFile(archive, "w", zipfile.ZIP_DEFLATED, compresslevel=6) as zf:
    for folder, _, files in os.walk(root):
        for file in files:
            path = os.path.join(folder, file)
            zf.write(path, os.path.relpath(path, args.out))
size = lambda path: sum(os.path.getsize(os.path.join(d, f)) for d, _, fs in os.walk(path) for f in fs)
print(f"{root}: {size(root) / 2**20:.0f} MB unpacked, zip {os.path.getsize(archive) / 2**20:.0f} MB")
print(f"  ThreadTerm.exe {os.path.getsize(os.path.join(app, 'ThreadTerm.exe')) / 2**20:.1f} MB")
for entry in sorted(os.listdir(os.path.join(app, "runtime"))):
    path = os.path.join(app, "runtime", entry)
    print(f"  runtime/{entry} {(size(path) if os.path.isdir(path) else os.path.getsize(path)) / 2**20:.1f} MB")
