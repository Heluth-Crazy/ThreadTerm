# Zero-config, cross-file code navigation

## Owner requests (2026-11-14)
- "代码跳转功能还需要配置各种依赖，太过麻烦，对于用户来说，应该要简易化，但是功能不能简化"
- "我需要的是跨类跳转，不是同类下跳转"
- Decision ("小的自带，大的一键下载"):
  - TS/JS and Python language servers ship inside the installer.
  - Rust and Java tools are a one-click download. Java gets a private JRE, as VS Code's Java extension does, so the
    user never installs a JDK.
  - Existing installs are detected first. Manual paths stay as an Advanced option. No feature may be lost.

## Current state (read before designing)
- Code: runtime/src/editor_navigation (adapters.rs `resolve`/`detect`/`executable`/`find_java`, manager.rs,
  transport.rs) and the renderer's EditorNavigationPanel.tsx.
- Parent specs: .trellis/tasks/11-05-editor-navigation/prd.md and 11-05-editor-navigation-lsp/ (design.md,
  language-tools-current.md, wire-contract.md).
- Servers come from absolute paths the user configures, or from PATH. Java prefers a JRE that ships beside an
  editor extension's JDT LS, and needs Java 21+.
- Java Maven/Gradle import is disabled. External-library and archive sources are unsupported, and so is
  decompilation (11-05 "lightweight scope"). In real Maven/Gradle projects, cross-class jumps break.
- The runtime (threadterm-v3-runtime.exe) spawns servers.
- DSE constraint: see .trellis/tasks/11-05-editor-navigation/dse-compatibility.md.
  - On the owner's client machines a transparent-encryption driver lets only authorized processes read plaintext.
    ThreadTerm.exe is authorized; the runtime and other binaries may not be.
  - A server reading unopened files from disk may see ciphertext, while didOpen buffers are plaintext. That looks
    like "jumps only work inside the open file".

## R1. Zero-config provisioning
- **Resolution order per language:**
  1. the Advanced manual path;
  2. a ThreadTerm-managed install;
  3. bundled;
  4. trusted user installs: PATH, rustup, a VS Code extension's JDT LS plus its JRE, JAVA_HOME.

  Keep the 11-05 rule: never execute project-provided launchers or tool configs.
- **Bundled:** pinned `typescript-language-server` + `typescript`, and pinned `pyright`.
  - Ship them as electron-builder `extraResources`, outside asar. Dev mode uses node_modules.
  - Run them with the ThreadTerm executable in Node mode (`ELECTRON_RUN_AS_NODE=1`); the desktop tells the runtime
    its executable path. Then no system Node is needed, and under DSE the reading process is ThreadTerm.exe.
  - TS uses the project's own node_modules/typescript lib when present, otherwise the bundled one.
- **Managed one-click installs** go to `%LOCALAPPDATA%\ThreadTermV3\language-tools\<tool>\<version>`.
  - Versions and SHA-256 hashes are pinned in source.
  - Download to a temp folder, verify, then rename atomically. Downloads are cancellable and report progress.
  - Honour the system proxy and HTTPS_PROXY.
  - "Install from file…" takes a user-selected archive for offline machines and checks it against the same hash.
  - Offer Repair and Remove.
  - **Rust:** if rustup exists, one click runs `rustup component add rust-analyzer rust-src` (rust-src is needed for
    std targets). Otherwise download the pinned rust-analyzer release.
  - **Java:** pinned JDT LS plus a pinned Temurin JRE 21, and Lombok support if the project uses it.
- **UX:** a definition request whose server is missing shows one inline prompt in the editor, for example "Rust code
  navigation needs rust-analyzer (about 15 MB). [Install]".
  - One click installs it, shows progress in place, then retries the original request.
  - Settings lists each language with its status, version and source (Built-in / ThreadTerm / VS Code / System /
    Custom), with Install, Repair, Remove, and the Advanced path. The primary line has no jargon.
  - Match the Mac-style settings forms; invent no new visual language.
- **Unchanged:** no language-server process before the first semantic action (11-05 AC3), and downloads happen only
  on an explicit click.

## R2. Cross-file and cross-class navigation (the owner's core need)
- **Definition across files, classes, packages, modules and crates** in all five languages:
  - TS/JS imports, including tsconfig `paths` and workspace packages;
  - Python imports, including the project venv (auto-detect .venv, venv, poetry) so site-packages resolve;
  - Rust modules and workspace crates;
  - Java classes and packages in plain, Maven and Gradle projects.
- **Add Go to Type Definition and Go to Implementation** (interface or abstract method to its implementations),
  with the multi-result chooser and the same gesture and menu system: context menu, plus conventional shortcuts if
  they are free. Document the shortcuts.
- **Java build systems:**
  - Enable Maven import, offline first from the local ~/.m2. Allow online dependency resolution only with the
    user's permission.
  - Gradle import runs the project's build scripts, so ask once per project ("Import Gradle project? This runs the
    project's Gradle build.") and remember the answer.
  - Show progress, keep resource limits, and stay cancellable.
- **Library targets open read-only:**
  - Java: through JDT LS `java/classFileContents` as `jdt://` read-only tabs. Use source attachments when
    available, otherwise JDT LS's decompiled or disassembled content.
  - TS: .d.ts files in node_modules. Python: site-packages and typeshed stubs. Rust: std (rust-src) and
    ~/.cargo/registry.
  - Files outside the workspace get a scoped read-only grant per navigation result; they are never writable.
- Generated or macro code may stay unsupported, but must say so explicitly.

## R3. DSE readability
- The bundled JS servers run as ThreadTerm.exe (R1).
- Native servers (java.exe from the private JRE, rust-analyzer.exe) need a check that the server can read unopened
  project files. Example: a cheap symbol query on an unopened file, compared with ThreadTerm's own read.
- If the check fails, show an actionable message: "Your file-protection software may need to allow <exe path>",
  with a copy-path button. Never create plaintext shadow copies.

## Acceptance
- **Fresh-machine simulation** (isolated PATH, no VS Code, no rustup, no Java): TS/JS and Python cross-file
  definition works with zero setup.
- **Rust and Java** install with one click from a local fixture HTTP server serving the pinned archives; record at
  least one real download as a manual check. Cross-file definition then works.
- **Real-server fixtures:**
  - cross-file and cross-class definition, type definition and implementation;
  - a Java Maven and a Gradle project, offline, with pre-seeded caches;
  - jumps into JDK and Maven-dependency classes;
  - a Python venv package, a TS path alias, a Rust workspace crate, and Rust std.
- **Security:** a hash mismatch is rejected; partial downloads are cleaned up; no project launcher runs; the Gradle
  prompt appears.
- **Lifecycle:** the 11-05 checks still pass (zero processes before action, idle cleanup).
- **Gates:** `npm run check:fast -- --working-tree`, `cargo test --lib editor_navigation`, the affected probes, and
  the full `npm run check` before merge.
