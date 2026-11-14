# Code navigation

Code navigation starts when you ask for a definition, type, implementation, or file symbol. Opening a file or typing starts no language service. Services stop after five idle minutes; **Stop service** stops the current context immediately.

| Action in a focused source editor | Shortcut |
| --- | --- |
| Go to Definition | F12, Ctrl+B, or Ctrl+click |
| Go to Type Definition | Ctrl+Shift+F12 |
| Go to Implementation | Editor context menu |
| Symbols in File | Ctrl+F12 |
| Back / Forward | Ctrl+Alt+Left / Ctrl+Alt+Right |

Go to Implementation has no assigned shortcut because Ctrl+F12 already opens file symbols and Ctrl+Alt+B already opens the workbench panel. Multiple results use the same searchable keyboard chooser. Terminal and diff shortcuts retain their existing behavior.

TypeScript, JavaScript, and Python tools are built in. Rust and Java offer **Install** beside the editor's message when needed. Installation shows progress and can be cancelled; successful installation retries the original lookup only while its source and owner are still current. Settings lists each language's availability and tool source. Manual paths are under **Advanced options** and override managed, built-in, and system tools.

Java installation includes its own Java runtime and compiler, JDT LS, and Lombok. On offline computers, **Install from file…** accepts the three matching Java ZIP, JDT LS TAR.GZ, and Lombok JAR files in any selection order. Rust accepts its matching ZIP. All files must match the pinned SHA-256 values in the task's pin manifest. Repair uses the same verified artifacts; Remove only removes ThreadTerm-managed tools. An existing rustup installation uses the official rust-analyzer and rust-src components after an explicit Install click.

Maven imports begin offline using the existing local cache. Downloading Maven dependencies requires a separate project permission. Gradle imports require accepting **Import Gradle project? This runs the project's Gradle build.** The choice is remembered for that project. Gradle remains offline, uses trusted installed/cached Gradle, and never runs a project's wrapper. Rust build scripts and procedural macros stay disabled. Generated or macro-only source may have no navigation target.

Library targets open read-only. Pane library tabs are temporary and are not restored after restart. They do not offer Save, drafts, or agent actions. Access is granted only to an exact result from the current navigation context, rather than to arbitrary outside-workspace paths. Java archive content is obtained from JDT LS; available source attachments take precedence over its class representation.

TypeScript uses a project's compiler library when present and the built-in library otherwise; normal tsconfig path mappings remain active. Python recognizes `.venv`, `venv`, and the Poetry cache entry bound to the exact project path without running a project interpreter.

For protected files, built-in JS servers use the desktop executable in Node mode. Native Rust and Java tools receive a check against an unopened file's editor-visible content. A confirmed mismatch shows the executable path and **Copy path** so it can be allowed in the file-protection software. An inconclusive check does not claim access succeeded. No plaintext project copies are made. Actual compatibility depends on the endpoint's protection policy and must be checked on that machine.

The private Java download includes compiler modules because modern Gradle needs them even to import a project. No system JDK is required. Library content uses existing local source attachments first and local decompilation otherwise; it does not trigger an unapproved source download.
