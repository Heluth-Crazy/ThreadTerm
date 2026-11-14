# Execution

1. S1: establish provisioning order and bundled Electron Node launches; validate isolated real TS/Python servers; commit.
2. S2: integrate explicit managed installs, offline archives, progress/cancellation/repair/remove, inline install and grouped Settings; commit.
3. S3: enable permissioned Java imports and scoped read-only library targets; commit.
4. S4: add type definition/implementation, Python venv and TS aliases; commit.
5. S5: native server readability check with actionable path feedback; commit.

Before each source edit run CodeGraph impact against the main index and save results here. Before every commit run affected tests, editor_navigation Rust tests for runtime changes, and check:fast -- --working-tree. Use single-job/single-thread Rust commands and check >=8 GiB available memory. Only one heavy command at a time. Real-server claims require real fixtures, separate from fake-server security/lifecycle coverage.
