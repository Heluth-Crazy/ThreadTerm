# Bundled JavaScript language-tool pins

The package lock is the source of truth. On 2026-11-14, the three resolved npm
tarballs were downloaded to the ignored `qa/results/language-tools/` directory.
Each downloaded byte stream matched the package lock's SHA-512 integrity value;
the SHA-256 values below are recorded for release evidence.

| Package | Version | SHA-256 | npm lock SHA-512 verified |
| --- | --- | --- | --- |
| `typescript-language-server` | 6.0.3 | `96c1b2aa0cd72db1d653438870f3b2b4cd6b2b508ca4903ce7c798dda59bc151` | `sha512-iAxKyLXRNbnxGfCGZ/j4ilAb0PSNommvTvcghF8B8sq5JFGDKEQwzNEFZ0KTYEwzcA7rtRa+2OPeouiFR8L5KA==` |
| `typescript` | 5.9.3 | `10e108c9cf7d5f2879053dff18515fb405abf2ccef63eaaf017d9c571687a1d3` | `sha512-jl1vZzPDinLr9eUt3J/t7V6FgNEw9QjvBPdysz9KfQDD41fQrC2Y4vKQdiaUpFT4bXlb1RHhLpp8wtm6M5TgSw==` |
| `pyright` | 1.1.414 | `bf5f473f6167c0d14175492c3263d783b4489a6956e1c06c18e15228e3a3fa42` | `sha512-FPZZb51jepDX4eP7TEYDeNFtmE3WgwkkEcJpvH3/QmUSsj0EAy3LXu+xB4T/FWDejtsXlCfFr/rbWFjwuwuXww==` |

The resolved tarball URLs are the `resolved` fields in `package-lock.json`:

- `https://registry.npmjs.org/typescript-language-server/-/typescript-language-server-6.0.3.tgz`
- `https://registry.npmjs.org/typescript/-/typescript-5.9.3.tgz`
- `https://registry.npmjs.org/pyright/-/pyright-1.1.414.tgz`

## Resource closure review

The three package manifests have no production `dependencies`. TypeScript and
Pyright ship their runtime code in `lib` and `dist`, respectively. The TypeScript
language-server package is an ESM Rollup bundle: its `lib/cli.mjs` has only
Node built-in imports and delegates compiler loading to TypeScript. Therefore
the three explicit `extraResources` directories form the required runtime
closure. Pyright's optional `fsevents` is macOS-only and is not needed by the
Windows installer. This conclusion should be rechecked if any pin changes.
