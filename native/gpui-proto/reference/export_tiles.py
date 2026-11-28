"""Exports the AgentTile marks of the desktop app (`renderer/src/components/PrototypeIcon.tsx`: `tileMarks`, and
`brands.gemini` for the Gemini tile) into `assets/tiles/`.

GPUI draws an SVG *image* at 2x its own size and then shrinks it, which blurs a 12 px mark. So every mark is split
into one-colour layers (`<name>-<n>.svg`), each drawn as a mask at the tile's exact size in its colour; Gemini's
gradient mark stays one image (`gemini.svg`). The layer colours are printed for `tiles.rs`.

Usage: python -I export_tiles.py <PrototypeIcon.tsx>
"""
import json
import re
import sys
from pathlib import Path

source = Path(sys.argv[1]).read_text(encoding="utf-8")
out = Path(__file__).resolve().parents[1] / "assets" / "tiles"


def table(name):
    body = source[source.index(f"const {name}"):]
    body = body[:body.index("};")]
    return {key: json.loads(value) for key, value in re.findall(r'^\s*"([a-z]+)":\s*("(?:[^"\\]|\\.)*")', body, re.M)}


marks = table("tileMarks")
brands = table("brands")
for old in out.glob("*.svg"):
    old.unlink()
for name, mark in marks.items():
    layers = {}
    for path in re.findall(r"<path\b[^>]*/>", mark):
        fill = re.search(r'fill="([^"]+)"', path).group(1)
        stroke = re.search(r'stroke="([^"]+)"', path)
        colour = stroke.group(1) if fill == "none" and stroke else fill
        layers.setdefault(colour, []).append(re.sub(r'(fill|stroke)="(?!none)[^"]+"', r'\1="#000"', path))
    for i, (colour, paths) in enumerate(layers.items()):
        (out / f"{name}-{i}.svg").write_text(f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24">{"".join(paths)}</svg>', encoding="utf-8")
        print(f"{name}-{i}: {colour}")
(out / "gemini.svg").write_text(f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24">{brands["gemini"]}</svg>', encoding="utf-8")
print("gemini: image")
