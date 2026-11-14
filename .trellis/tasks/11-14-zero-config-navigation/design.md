# Implementation design

Keep the existing on-demand, host-owned navigation manager and bounded LSP transport. Add trusted desktop launch metadata for bundled Node servers, adapter-owned resolution precedence, and a separate managed-tool installer with pinned artifacts. Installation remains explicit and does not launch a language server. Preserve manual overrides.

Extend narrow navigation methods for type definitions, implementations, and result-bound read-only library access; never accept arbitrary LSP commands or filesystem paths. Java import permissions are persisted by canonical project and default to offline Maven and no Gradle execution. Native readability checks compare an unopened source query with an editor-visible source sample and expose the exact server path on a mismatch without copying source.

Settings reuse existing Mac-style grouped forms. Inline install feedback keeps the editor available and retries only the originating, still-current request.

## Ownership

Main: runtime adapters, manager, transport, integration, task progress and commits.
Desktop worker: bundled npm pins/packaging and trusted desktop launch environment.
Installer worker: new runtime managed installer module and its unit tests; no manager/adapters edits.
UI worker: renderer navigation settings, inline installs and semantic actions; protocol changes coordinated with main.

All edits are confined to tt-nav. The main worktree is read-only except the explicitly requested shared Cargo cache.
