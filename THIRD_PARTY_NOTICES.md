# Third-party notices

## Local chat math and diagrams

The native chat renderer embeds these browser resources in the executable. They run only in
the transient, isolated WebView2 renderer and receive no network access. Mermaid's published
production bundle retains the dependencies listed below under their respective licences.

| Component | Version | Upstream project | Copyright | Licence |
| --- | --- | --- | --- | --- |
| KaTeX | 0.19.0 | https://github.com/KaTeX/KaTeX | Copyright (c) 2013–2020 Khan Academy and other contributors | MIT |
| Mermaid | 12.1.0 | https://github.com/mermaid-js/mermaid | Copyright (c) 2014–2022 Knut Sveidqvist | MIT |
| DOMPurify | 3.4.15 | https://github.com/cure53/DOMPurify | Copyright (c) Cure53 | MPL-2.0 or Apache-2.0 |

No GPL component is bundled. KaTeX and Mermaid's complete MIT licence text is carried in
their published package licences. DOMPurify is distributed under the MPL-2.0 or Apache-2.0 option.

The following conservative closure records each installed production dependency reachable from
Mermaid 12.1.0. It retains upstream declaration packages as well as browser code, so the notice
covers the compiled module graph even where a published minified chunk tree has removed a type
or host-only branch. Package metadata was read from the locked installed node_modules tree.

| Mermaid production dependency closure | Version | Licence |
| --- | --- | --- |
| @antfu/install-pkg | 2.1.0 | MIT |
| @braintree/sanitize-url | 7.1.2 | MIT |
| @chevrotain/cst-dts-gen | 13.2.0 | Apache-2.0 |
| @chevrotain/gast | 13.2.0 | Apache-2.0 |
| @chevrotain/regexp-to-ast | 13.2.0 | Apache-2.0 |
| @chevrotain/types | 13.2.0 | Apache-2.0 |
| @chevrotain/utils | 13.2.0 | Apache-2.0 |
| @iconify/types | 2.0.0 | MIT |
| @iconify/utils | 3.1.7 | MIT |
| @mermaid-js/parser | 2.0.1 | MIT |
| @types/d3 | 7.4.3 | MIT |
| @types/d3-array | 3.2.2 | MIT |
| @types/d3-axis | 3.0.6 | MIT |
| @types/d3-brush | 3.0.6 | MIT |
| @types/d3-chord | 3.0.6 | MIT |
| @types/d3-color | 3.1.3 | MIT |
| @types/d3-contour | 3.0.6 | MIT |
| @types/d3-delaunay | 6.0.4 | MIT |
| @types/d3-dispatch | 3.0.7 | MIT |
| @types/d3-drag | 3.0.7 | MIT |
| @types/d3-dsv | 3.0.7 | MIT |
| @types/d3-ease | 3.0.2 | MIT |
| @types/d3-fetch | 3.0.7 | MIT |
| @types/d3-force | 3.0.10 | MIT |
| @types/d3-format | 3.0.4 | MIT |
| @types/d3-geo | 3.1.1 | MIT |
| @types/d3-hierarchy | 3.1.7 | MIT |
| @types/d3-interpolate | 3.0.4 | MIT |
| @types/d3-path | 3.1.1 | MIT |
| @types/d3-polygon | 3.0.2 | MIT |
| @types/d3-quadtree | 3.0.6 | MIT |
| @types/d3-random | 3.0.4 | MIT |
| @types/d3-scale | 4.0.9 | MIT |
| @types/d3-scale-chromatic | 3.1.0 | MIT |
| @types/d3-selection | 3.0.12 | MIT |
| @types/d3-shape | 3.2.0 | MIT |
| @types/d3-time | 3.0.4 | MIT |
| @types/d3-time-format | 4.0.3 | MIT |
| @types/d3-timer | 3.0.2 | MIT |
| @types/d3-transition | 3.0.9 | MIT |
| @types/d3-zoom | 3.0.9 | MIT |
| @types/geojson | 7946.0.16 | MIT |
| @types/trusted-types | 2.0.7 | MIT |
| @upsetjs/venn.js | 2.0.0 | MIT |
| chevrotain | 13.2.0 | Apache-2.0 |
| commander | 5.1.0 | MIT |
| cose-base | 1.0.3 | MIT |
| cytoscape | 3.34.3 | MIT |
| cytoscape-cose-bilkent | 4.1.0 | MIT |
| cytoscape-fcose | 2.2.0 | MIT |
| d3 | 7.9.0 | ISC |
| d3-array | 3.2.4 | ISC |
| d3-axis | 3.0.0 | ISC |
| d3-brush | 3.0.0 | ISC |
| d3-chord | 3.0.1 | ISC |
| d3-color | 3.1.0 | ISC |
| d3-contour | 4.0.2 | ISC |
| d3-delaunay | 6.0.4 | ISC |
| d3-dispatch | 3.0.1 | ISC |
| d3-drag | 3.0.0 | ISC |
| d3-dsv | 3.0.1 | ISC |
| d3-ease | 3.0.1 | BSD-3-Clause |
| d3-fetch | 3.0.1 | ISC |
| d3-force | 3.0.0 | ISC |
| d3-format | 3.1.2 | ISC |
| d3-geo | 3.1.1 | ISC |
| d3-hierarchy | 3.1.2 | ISC |
| d3-interpolate | 3.0.1 | ISC |
| d3-path | 3.1.0 | ISC |
| d3-polygon | 3.0.1 | ISC |
| d3-quadtree | 3.0.1 | ISC |
| d3-random | 3.0.1 | ISC |
| d3-sankey | 0.12.3 | BSD-3-Clause |
| d3-scale | 4.0.2 | ISC |
| d3-scale-chromatic | 3.1.0 | ISC |
| d3-selection | 3.0.0 | ISC |
| d3-shape | 3.2.0 | ISC |
| d3-time | 3.1.0 | ISC |
| d3-time-format | 4.1.0 | ISC |
| d3-timer | 3.0.1 | ISC |
| d3-transition | 3.0.1 | ISC |
| d3-zoom | 3.0.0 | ISC |
| dagre-d3-es | 7.0.14 | MIT |
| dayjs | 1.11.23 | MIT |
| delaunator | 5.1.0 | ISC |
| dompurify | 3.4.15 | (MPL-2.0 OR Apache-2.0) |
| elkjs | 0.9.3 | EPL-2.0 |
| es-toolkit | 1.52.0 | MIT |
| hachure-fill | 0.5.2 | MIT |
| iconv-lite | 0.6.3 | MIT |
| import-meta-resolve | 4.2.0 | MIT |
| internmap | 2.0.3 | ISC |
| katex | 0.19.0 | MIT |
| khroma | 2.1.0 | MIT |
| layout-base | 1.0.2 | MIT |
| lodash-es | 4.18.1 | MIT |
| marked | 18.0.12 | MIT |
| mermaid | 12.1.0 | MIT |
| package-manager-detector | 1.9.0 | MIT |
| path-data-parser | 0.1.0 | MIT |
| points-on-curve | 0.2.0 | MIT |
| points-on-path | 0.2.1 | MIT |
| robust-predicates | 3.0.3 | Unlicense |
| roughjs | 4.6.6 | MIT |
| rw | 1.3.3 | BSD-3-Clause |
| safer-buffer | 2.1.2 | MIT |
| stylis | 4.4.0 | MIT |
| tinyexec | 1.3.1 | MIT |
| ts-dedent | 2.3.0 | MIT |
| uuid | 14.0.3 | MIT |

ThreadTerm includes colour data adapted from the community palettes below (ready-made themes in
`renderer/src/themePresets.ts`, terminal colours in `renderer/src/terminalTheme.ts`). No upstream source code is
bundled; only colour values were mapped onto ThreadTerm's colour roles. Each palette stays under its own licence
and copyright (MIT, except Tokyo Night: Apache License 2.0).

## Palettes

| Palette | Upstream project | Copyright | Licence |
| --- | --- | --- | --- |
| GitHub Light / GitHub Dark | GitHub Primer primitives — https://github.com/primer/primitives | Copyright (c) GitHub, Inc. | MIT |
| Solarized Light / Solarized Dark | Solarized — https://github.com/altercation/solarized (Ethan Schoonover) | Copyright (c) 2011 Ethan Schoonover | MIT |
| Catppuccin Latte / Catppuccin Mocha | Catppuccin palette — https://github.com/catppuccin/palette | Copyright (c) 2021 Catppuccin | MIT |
| Rosé Pine Dawn / Rosé Pine | Rosé Pine palette — https://github.com/rose-pine/rose-pine-theme | Copyright (c) 2022 Rosé Pine | MIT |
| Gruvbox Light / Gruvbox Dark | Gruvbox — https://github.com/morhetz/gruvbox | Copyright (c) 2013 Pavel Pertsev | MIT |
| Nord | Nord — https://github.com/nordtheme/nord | Copyright (c) 2016-present Sven Greb | MIT |
| Tokyo Night | Tokyo Night — https://github.com/folke/tokyonight.nvim | Copyright (c) 2021 Folke Lemaitre | Apache-2.0 (https://www.apache.org/licenses/LICENSE-2.0) |
| Dracula | Dracula for Visual Studio Code — https://github.com/dracula/visual-studio-code | Copyright (c) 2021 Dracula Theme | MIT |

ThreadTerm Light and ThreadTerm Dark are ThreadTerm's own colours (`renderer/src/styles.css`, this repository's
`LICENSE`).

## GPUI file icons and T3-inspired interaction design

The native GPUI shell includes a port of the filename-to-token priority and the
light/dark colour values used by T3 Code for its Pierre file-icon presentation.
It also includes Pierre's two-layer file-icon geometry. ThreadTerm does not
include T3 Code marks, logos, Nightly artwork, or other brand materials.

| Component | Upstream project | Copyright | Licence |
| --- | --- | --- | --- |
| File icon geometry and token rules | [@pierre/trees 1.0.0](https://www.npmjs.com/package/@pierre/trees) | Copyright 2025 Pierre Computer Company | Apache-2.0 |
| File-icon colour values and interface behaviour | [T3 Code](https://github.com/t3tools/t3code) | Copyright (c) 2026 T3 Tools Inc. | MIT |

Pierre's required notice follows.

> This project includes some code derived from [@headless-tree/core](https://github.com/lukasbach/headless-tree).
>
> The initial version of this project used `headless-tree` as the underlying tree implementation. We have since
> written our own core at `packages/path-store`, but many of the best ideas from `headless-tree` made their way to
> `path-store` and `trees`. It's hard to identify exactly which code this is at this point, but definitely things like
> the drag and drop implementation and the general list approach to rendering and I'm sure more. The work that
> `@lukasbach` has contributed to this space is greatly appreciated. `<3`

The included derivative does not use Pierre's `headless-tree` implementation. The upstream notice is reproduced above
as supplied by Pierre. The complete Pierre Apache-2.0 license and notice are carried verbatim in
`native/gpui-proto/third_party/Pierre-LICENSE.md` and `native/gpui-proto/third_party/Pierre-NOTICE.md`. T3 Code's MIT
license text appears below with the other MIT-licensed source attributions.

## GPUI Windows patches

The native workspace carries local copies of GPUI Kit's existing Apache-2.0 dependencies
`gpui-pre` and `gpui-pre-windows`, both version 0.3.14. ThreadTerm modified the frame
and Windows input paths to resolve the frontmost hitbox at the coordinates of each
Windows hit-test message. The GPUI copy also supports dismissing and suppressing tooltips
on popup triggers (`elements/div.rs`) and exposes the shared anchored placement calculation
for menu geometry tests. ThreadTerm extended the Windows crate's existing `fxc.exe`
build step to embed DirectX shader bytecode by default in every build profile. Shader
developers can opt into reading and compiling the vendored HLSL at runtime with the
`gpui-pre-windows/runtime-shader-compilation` Cargo feature. The local window options
also let the shell opt in to native DWM rounding on Windows 11 and an antialiased
DirectComposition clip on Windows 10, leaving the Win32 input frame intact.
The licenses are in
`native/vendor/gpui-pre/LICENSE-APACHE` and `native/vendor/gpui-pre-windows/LICENSE-APACHE`.
The workspace also patches `gpui-base` 0.11.0, published from GPUI Kit commit
`e97fe438129c5e4ccab504f2e6fafd9a4e396bba`. Its local copy adds opt-in Markdown
and rendering hooks for the chat transcript. The license and patch notes are in
`native/vendor/gpui-base/LICENSE-APACHE` and `native/vendor/gpui-base/README.md`.
[GPUI Kit](https://github.com/longbridge/gpui-kit)

## Licence text

Tokyo Night's colour values are used under the Apache License, Version 2.0
(https://www.apache.org/licenses/LICENSE-2.0); the only modification is the mapping onto ThreadTerm's colour roles.
Every other palette above is used under the MIT License:

The MIT License (MIT)

Permission is hereby granted, free of charge, to any person obtaining a copy of this software and associated
documentation files (the "Software"), to deal in the Software without restriction, including without limitation the
rights to use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of the Software, and to permit
persons to whom the Software is furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all copies or substantial portions of the
Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE
WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR
COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR
OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.

## Contrast adjustments to the mockup palette data

`renderer/src/themePresets.test.ts` enforces WCAG ratios for every preset: text >= 4.5:1 on panel, editor and sidebar;
secondary text >= 3:1 on panel and frame; accent text on accent >= 4.5:1; accent on panel >= 3:1; ANSI 1-6 >= 3:1 on
the editor background. Some official colours miss those floors, so the following values differ from
`prototypes/appearance/themes.js`. Two kinds of adjustment are used:

- **Official tone swap** — another colour of the same published palette (e.g. Gruvbox's faded light-background
  variants, Gruvbox's bright red, Solarized `base02`/`base03`).
- **Derived tone** — the palette has no darker or lighter tone of that hue on that surface, so the official colour is
  mixed toward the palette's own darkest/lightest tone by the smallest step that clears the floor. These are marked
  below; they are the only values that are not literal upstream colours.

| Preset | Key | themes.js | Now | Kind | Measured |
| --- | --- | --- | --- | --- | --- |
| solarized-light | sidebar | `#e4ddc6` | `#fdf6e3` (base3) | official | text on sidebar 3.96 -> 4.99 |
| solarized-light | accent | `#268bd2` | `#073642` (base02) | official | accent text on accent 3.41 -> 12.05 |
| solarized-light | ansi[2] green | `#859900` | `#7f9403` | derived (5% toward base02) | 2.97 -> 3.17 |
| solarized-light | ansi[3] yellow | `#b58900` | `#ac8503` | derived (5% toward base02) | 2.98 -> 3.19 |
| solarized-light | ansi[6] cyan | `#2aa198` | `#289c94` | derived (5% toward base02) | 2.93 -> 3.10 |
| solarized-dark | editor | `#073642` | `#002b36` (base03) | official | text 4.86 -> 5.61, ANSI 1 2.81 -> 3.25, ANSI 5 2.86 -> 3.30 |
| solarized-dark | accent / accentFg | `#268bd2` / `#fdf6e3` | `#2aa198` (cyan) / `#002b36` (base03) | official | accent text on accent 3.41 -> 4.75 |
| catppuccin-latte | ansi[2] green | `#40a02b` | `#419c2e` | derived (5% toward Latte text) | 2.96 -> 3.09 |
| catppuccin-latte | ansi[3] yellow | `#df8e1d` | `#ba7e30` | derived (25% toward Latte text) | 2.31 -> 3.04 |
| catppuccin-latte | ansi[5] magenta | `#ea76cb` | `#c36cb3` | derived (25% toward Latte text) | 2.34 -> 3.04 |
| rose-pine-dawn | ansi[3] gold | `#ea9d34` | `#b98242` | derived (30% toward Dawn text) | 2.16 -> 3.19 |
| rose-pine-dawn | ansi[6] rose | `#d7827e` | `#c97c7b` | derived (10% toward Dawn text) | 2.74 -> 3.04 |
| gruvbox-light | ansi[2] green | `#98971a` | `#79740e` | official (faded green) | 2.73 -> 4.29 |
| gruvbox-light | ansi[3] yellow | `#d79921` | `#b57614` | official (faded yellow) | 2.19 -> 3.33 |
| gruvbox-light | ansi[6] aqua | `#689d6a` | `#427b58` | official (faded aqua) | 2.80 -> 4.40 |
| gruvbox-dark | ansi[1] red | `#cc241d` | `#fb4934` | official (bright red) | 2.40 -> 3.82 |
| nord | editor | `#3b4252` | `#2e3440` (nord0) | official | text 8.26 -> 10.26, ANSI 1 2.46 -> 3.05 |

Everything else (all other presets and roles) matches `prototypes/appearance/themes.js` exactly.

## Native usage brand marks

The seven usage-provider tile masks below are mechanically derived into
single-colour native SVG layers by `native/gpui-proto/reference/export_tiles.py`.
Lobe Icons publishes its listed marks under the MIT License (Copyright (c) 2023
LobeHub) and derives them from the respective vendors' published marks.
GitHub Copilot and ZCode use CC Switch's exact bundled product assets under its
MIT License (Copyright (c) 2025 Jason Young). The latter was traced from CC
Switch's 1024 px PNG into the white mark's three geometry paths. Oh My Pi has
no mark with a clear reusable licence and continues to use its existing shell
glyph.

| Native tile files | Source | Licence |
| --- | --- | --- |
| `agy-0.svg` | `https://raw.githubusercontent.com/lobehub/lobe-icons/master/src/Antigravity/components/Mono.tsx` | MIT |
| `copilot-0.svg` | `https://raw.githubusercontent.com/farion1231/cc-switch/main/src/icons/extracted/githubcopilot.svg` | MIT |
| `dsh-0.svg` | `https://raw.githubusercontent.com/lobehub/lobe-icons/master/src/DeepSeek/components/Mono.tsx` | MIT |
| `zcode-0.svg` | `https://raw.githubusercontent.com/farion1231/cc-switch/main/src/icons/extracted/zcode.png` | MIT |
| `codebuddy-0.svg` | `https://raw.githubusercontent.com/lobehub/lobe-icons/master/src/CodeBuddy/components/Mono.tsx` | MIT |
| `workbuddy-0.svg` | `https://raw.githubusercontent.com/lobehub/lobe-icons/master/src/WorkBuddy/components/Color.tsx` | MIT |
| `mcode-0.svg` | `https://raw.githubusercontent.com/lobehub/lobe-icons/master/src/Minimax/components/Mono.tsx` | MIT |

## Native usage ledger readers

The Gemini CLI, GitHub Copilot CLI, Antigravity, Oh My Pi (shared Pi parser),
ZCode, DeepSeek Harness, CodeBuddy, WorkBuddy, MiniMax Code and Kimi Desktop
journal and SQLite parsing adapt the corresponding CC Switch 4.0.45 readers.
The source files are in the upstream CC Switch repository under
[src-tauri/src/services](https://github.com/farion1231/cc-switch/tree/v4.0.45/src-tauri/src/services),
with filenames starting with "session_usage_".

MIT License

Copyright (c) 2025 Jason Young

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
