# P1 implementation notes

- The shared brief forbids writing in the main checkout. P1's task artifacts live at the same task-relative path on proto/parity-chat.
- The P1 worktree has no .codegraph directory. Call sites and runtime request handlers were traced by source search.
- The release runtime validates the sum of the complete base64 data URLs against 4,194,304 bytes. A lone PNG may contain at most 3,145,710 file bytes. The composer reports the remaining file-byte allowance for each selected format and the accepted / skipped names. Raising the runtime limit would require changing the supplied release runtime and its wire contract.
- The desktop derives Stop from the current session status and latest turn. A paused nonempty queue still uses the clock even if a persisted turn is marked in progress.
- The desktop session view renders the English group delivery instructions as a user message. The native session therefore uses the requested 投递详情 disclosure and keeps the human message visible.
- The release runtime expires outstanding approvals when a provider connects. A fixture-only SQLite trigger in the isolated P1 database kept the seeded visual question pending across reconnects. The replay removes that trigger at the end. Production approval expiry is unchanged.
- The original desktop crop for 29.02 starts at y=0. The comparison uses the answered-step value from the same original desktop frame, at the coordinates in the supplied DOM dump.
- The group rename control and delegates trigger inherit the outer shell's available space. Their remaining absolute-coordinate differences are listed in the result table. The native group input uses GPUI's internal multiline-text inset.
