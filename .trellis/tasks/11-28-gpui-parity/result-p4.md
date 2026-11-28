# GPUI parity P4

The changes are on `proto/parity-pages`. `db2ee395` restores the Workbench, existing-session picker, Inbox and session catalogue. `fc6c7917` aligns Settings controls and corrects the custom bubble colour.

## Findings

The comparison links open the desktop and native crops side by side. All full-size source windows were captured at 1440 × 900, scale 1. The Settings reference pages are dialog-local crops.

| Audit | Desktop element | Result | Comparison |
| --- | --- | --- | --- |
| 01.01 | Home destination versus native startup fallback | Fixed · `db2ee395`. Home opens from startup and the brand. An explicit session still opens directly. | [Pair](../../../../tt-qa-temp/parity-p4/after/pair-01.01.png) |
| 01.02 | 工作台 landing composition | Fixed · `db2ee395`. Centred 680 px Workbench column with draft, recents, pending work and catalogue link. | [Pair](../../../../tt-qa-temp/parity-p4/after/pair-01.02.png) |
| 01.03 | landing draft composer card | Fixed · `db2ee395`. 680 × 144.5 px composer using a separate new-chat draft. | [Pair](../../../../tt-qa-temp/parity-p4/after/pair-01.03.png) |
| 01.04 | landing draft textarea | Fixed · `db2ee395`. Multiline draft with the desktop placeholder and 500 UTF-16 unit limit. | [Pair](../../../../tt-qa-temp/parity-p4/after/pair-01.04.png) |
| 01.05 | landing Agent chooser | Fixed · `db2ee395`. Agent chooser at (519, 325), 95 × 28 px, with provider tile and availability. | [Pair](../../../../tt-qa-temp/parity-p4/after/pair-01.05.png) |
| 01.06 | landing project chooser | Fixed · `db2ee395`. Project chooser updates the available worktrees. | [Pair](../../../../tt-qa-temp/parity-p4/after/pair-01.06.png) |
| 01.07 | landing branch/directory chooser | Fixed · `db2ee395`. 204 × 28 px worktree chooser sends the selected directory to creation. | [Pair](../../../../tt-qa-temp/parity-p4/after/pair-01.07.png) |
| 01.08 | landing send action | Fixed · `db2ee395`. 26 × 26 px action at (1139, 326) carries the draft into creation. | [Pair](../../../../tt-qa-temp/parity-p4/after/pair-01.08.png) |
| 01.09 | Recent session list | Fixed · `db2ee395`. Five 32 px recent rows with session identity, project, time and status. Opening a session updates the persisted history. | [Pair](../../../../tt-qa-temp/parity-p4/after/pair-01.09.png) |
| 01.10 | inbox summary on Workbench | Fixed · `db2ee395`. Attention row uses the same pending-work count as the Inbox and opens it. | [Pair](../../../../tt-qa-temp/parity-p4/after/pair-01.10.png) |
| 01.11 | All terminals landing link | Fixed · `db2ee395`. The landing link opens All Terminals. | [Pair](../../../../tt-qa-temp/parity-p4/after/pair-01.11.png) |
| 25.01 | What the plus button opens | Fixed · `db2ee395`. The tab plus opens the scoped 520 px session picker in a 560 px dialog. The native scrim dims the background. The pinned GPUI renderer lacks desktop backdrop blur. | [Pair](../../../../tt-qa-temp/parity-p4/after/pair-25.01.png) |
| 25.02 | Search existing sessions | Fixed · `db2ee395`. Focused search filters by session title or provider, with keyboard selection and focus restoration. | [Pair](../../../../tt-qa-temp/parity-p4/after/pair-25.02.png) |
| 25.03 | Existing session identity and provider | Fixed · `db2ee395`. 31 px rows identify the existing session and its provider. | [Pair](../../../../tt-qa-temp/parity-p4/after/pair-25.03.png) |
| 25.04 | Project selector replaces scoped sessions | Fixed · `db2ee395`. The picker inherits the active project and canonical worktree, omitting open tabs and internal review sessions. | [Pair](../../../../tt-qa-temp/parity-p4/after/pair-25.04.png) |
| 25.05 | Group-creation row in add-tab dialog | Fixed · `db2ee395`. Group and agent creation remain available through New Session. The tab plus lists existing sessions. | [Pair](../../../../tt-qa-temp/parity-p4/after/pair-25.05.png) |
| 42.01 | page information architecture | Fixed · `db2ee395`. 800 px Inbox with separate decisions, acceptance, goals and other sessions. The unmodified capture has seven pending items. The seeded decision probe covers the interactive card states. | [Pair](../../../../tt-qa-temp/parity-p4/after/pair-42.01.png) |
| 42.02 | pending count in page title | Fixed · `db2ee395`. The title includes the computed pending count. | [Pair](../../../../tt-qa-temp/parity-p4/after/pair-42.02.png) |
| 42.03 | purpose subtitle | Fixed · `db2ee395`. The desktop Inbox purpose text sits below the title. | [Pair](../../../../tt-qa-temp/parity-p4/after/pair-42.03.png) |
| 42.04 | reminder Rules control | Fixed · `db2ee395`. Rules opens, edits and persists reminder settings. The monitor samples activity while enabled and resets stalled-session tracking after progress or an unsuccessful read. | [Pair](../../../../tt-qa-temp/parity-p4/after/pair-42.04.png) |
| 42.05 | new-goal composer | Fixed · `db2ee395`. The two-line goal composer accepts a draft of up to 2,000 UTF-16 units. | [Pair](../../../../tt-qa-temp/parity-p4/after/pair-42.05.png) |
| 42.06 | new-goal Agent/project/send row | Fixed · `db2ee395`. Agent and project selection feed goal creation. Explicit submission creates the goal and sends the draft. | [Pair](../../../../tt-qa-temp/parity-p4/after/pair-42.06.png) |
| 42.07 | Open/All feed filters | Fixed · `db2ee395`. Decision, acceptance and goal groups replace the open/all feed controls. | [Pair](../../../../tt-qa-temp/parity-p4/after/pair-42.07.png) |
| 42.08 | global Mark all read | Fixed · `db2ee395`. Individual entries expose read state in their context menu. | [Pair](../../../../tt-qa-temp/parity-p4/after/pair-42.08.png) |
| 42.09 | actionable filtering and card activation | Fixed · `db2ee395`. Pending decisions follow their matching answer, approval, denial, dismissal or expiry. Delegation acceptance uses its own receipt. New arrivals wait for explicit reveal. | [Pair](../../../../tt-qa-temp/parity-p4/after/pair-42.09.png) |
| 43.01 | session scope and rendered count | Fixed · `db2ee395`. The default catalogue and badge use the same 23 sessions. All Sessions includes 17 eligible archived sessions and renders 40 cards. | [Pair](../../../../tt-qa-temp/parity-p4/after/pair-43.01.png) |
| 43.02 | page summary | Fixed · `db2ee395`. The live summary reports total, running and attention counts for the filtered set. | [Pair](../../../../tt-qa-temp/parity-p4/after/pair-43.02.png) |
| 43.03 | Local history action | Fixed · `db2ee395`. Local History reads available history sources and provides filtering, detail and reload. | [Pair](../../../../tt-qa-temp/parity-p4/after/pair-43.03.png) |
| 43.04 | page options and scope menu | Fixed · `db2ee395`. Page options switch scope and manual order. | [Pair](../../../../tt-qa-temp/parity-p4/after/pair-43.04.png) |
| 43.05 | search terminals or output | Fixed · `db2ee395`. Search matches titles, metadata and read-only output previews. | [Pair](../../../../tt-qa-temp/parity-p4/after/pair-43.05.png) |
| 43.06 | project filter | Fixed · `db2ee395`. Project filter uses the selected project identity. | [Pair](../../../../tt-qa-temp/parity-p4/after/pair-43.06.png) |
| 43.07 | working-directory filter | Fixed · `db2ee395`. Directory filter uses canonical paths. | [Pair](../../../../tt-qa-temp/parity-p4/after/pair-43.07.png) |
| 43.08 | status filter | Fixed · `db2ee395`. Status filter uses session activity and runtime state. | [Pair](../../../../tt-qa-temp/parity-p4/after/pair-43.08.png) |
| 43.09 | Cards/List display switch | Fixed · `db2ee395`. Cards and List switch the layout of the same sessions. | [Pair](../../../../tt-qa-temp/parity-p4/after/pair-43.09.png) |
| 43.10 | session card information | Fixed · `db2ee395`. Four columns at 1440 px. UI Automation reports the first card at (279, 141), 270 × 160 px. Cards show provider, title, project/branch, status, latest output and expandable details. | [Pair](../../../../tt-qa-temp/parity-p4/after/pair-43.10.png) |
| 43.11 | per-session actions and organisation | Fixed · `db2ee395`. Session actions include open or history, selection, pin, bookmark, archive and follow. | [Pair](../../../../tt-qa-temp/parity-p4/after/pair-43.11.png) |
| 43.12 | selection, bulk actions and inspection rail | Fixed · `db2ee395`. Card selection opens the inspector without resuming the session. Multi-select exposes bulk follow and unfollow. | [Pair](../../../../tt-qa-temp/parity-p4/after/pair-43.12.png) |
| 57.01 | copied custom theme activation | Fixed · `fc6c7917`. An unforced launch restores the saved warm preset. The existing resolver already reads the saved selection. | [Pair](../../../../tt-qa-temp/parity-p4/after/pair-57.01.png) |
| 57.02 | frame, tabbar, chat and composer role colours | Fixed · `fc6c7917`. The capture contains the separate frame and surface swatches #f5f4ef and #fefdfb. | [Pair](../../../../tt-qa-temp/parity-p4/after/pair-57.02.png) |
| 57.03 | sidebar role colour | Fixed · `fc6c7917`. The sidebar uses #eeede6. | [Pair](../../../../tt-qa-temp/parity-p4/after/pair-57.03.png) |
| 57.04 | primary and secondary text swatches | Fixed · `fc6c7917`. Primary and muted text use #23221f and #6c6961. | [Pair](../../../../tt-qa-temp/parity-p4/after/pair-57.04.png) |
| 57.05 | accent colour on links and actions | Fixed · `fc6c7917`. Links and actions use #4f59c8. | [Pair](../../../../tt-qa-temp/parity-p4/after/pair-57.05.png) |
| 57.06 | derived user bubble and border swatches | Fixed · `fc6c7917`. Derived user bubbles use #ecebe9 and pane edges use #e4e2da. | [Pair](../../../../tt-qa-temp/parity-p4/after/pair-57.06.png) |
| 54 | Dark Inbox | Fixed · `db2ee395`. Same hierarchy and decision behaviour in the dark palette. | [Pair](../../../../tt-qa-temp/parity-p4/after/pair-54-dark-inbox.png) |

The matching entries in the audit’s “Desktop elements absent from GPUI” index refer to the same findings above. Home is covered by 01.02–01.11, the picker by 25.02–25.05, the Inbox by 42.01–42.09, the catalogue by 43.01–43.12 and custom colours by 57.01–57.06.

## Settings polish

| Element | Result | Evidence |
| --- | --- | --- |
| Switch rows and card padding | Fixed · `fc6c7917`. The 19 px track sits inside a 24 px control. A 12 px gap gives the desktop’s 36 px cadence. Cards already use the reference’s 16 px inset and the dialog measures 880 × 610. | [Shortcuts](../../../../tt-qa-temp/parity-p4/after/settings-shortcuts.png) · [Appearance](../../../../tt-qa-temp/parity-p4/after/settings-appearance.png) |
| Shortcut values | Fixed · `fc6c7917`. Values are left-aligned in 190 × 32 px controls. The first row has the desktop separator and inset. | [Dark shortcuts](../../../../tt-qa-temp/parity-p4/after/settings-shortcuts-dark.png) |
| Agent ellipsis | Fixed · `fc6c7917`. A bare 28 px button gains a background on hover and opens the action menu. | [Agents](../../../../tt-qa-temp/parity-p4/after/settings-agents.png) · [Open menu](../../../../tt-qa-temp/parity-p4/after/settings-agent-menu.png) |
| Antigravity tile and version | Verified with `fc6c7917`. The desktop uses a generic terminal mark for this provider. Native shows the same tile and the literal runtime-provided version in 10 px secondary text. The copied runtime advertises eight agents and the saved desktop reference shows seven. | [Dark agents](../../../../tt-qa-temp/parity-p4/after/settings-agents-dark.png) |

## Reported bugs

| Bug | Result on the P4 runtime |
| --- | --- |
| 1. Reading hid an unanswered decision | Fixed · `db2ee395`. The read flag changed and the target remained pending at the same bounds. Resolving that item removed only that decision. |
| 2. Sidebar badge and catalogue disagreed | Fixed · `db2ee395`. Default badge 23, default catalogue 23 cards, explicit All Sessions 40 cards. The raw snapshot has 57 sessions. It includes 13 removed sessions, 17 archived sessions and four current internal reviews. |
| 3. Incoming events moved the card under the pointer | Fixed · `db2ee395`. Original card bounds stayed identical while an arrival waited behind “新增 1 项”. Revealing it displayed the new decision. |
| 4. Dismissing a pending create opened the resulting session | Fixed · `db2ee395`. The form was dismissed before the real create receipt arrived. Home stayed visible and showed “已创建 · 打开”. |
| 5. Missing agents and incorrect branch target | Fixed · `db2ee395`. Provider choices expose availability and install/sign-in actions. The delayed-create probe created exactly one Codex chat in the selected scratch Git worktree with the saved draft intact, zero chat items and zero session processes. |

## Verification

- `cargo build -p threadterm-gpui-proto` passed. The compiler reported one unused legacy method, `sidebar::Tree::terminal_count`. The sidebar now calls the catalogue’s shared predicate.
- `cargo test -p threadterm-gpui-proto -- --test-threads=1` passed all 67 tests. Coverage includes read versus resolution, matching approval identity, stable Inbox order, delegation acceptance, reminder thresholds, worktree visibility, output previews, picker scope, recent history, provider readiness, draft length and displaced creation.
- `npm run check:fast -- --working-tree` passed all 14 steps. No runtime crate changed.
- Private-desktop PrintWindow replays exercised Home, picker, light/dark Inbox, Rules, catalogue scopes and filters, card inspection, bulk selection, Local History, light/dark Settings and the unforced custom theme. Search by output alone returned one matching chat. The failed-status filter returned three cards and the selected worktree returned 22. [Catalogue checks](../../../../tt-qa-temp/parity-p4/after/catalogue-validation.json)
- The captured live catalogue shows six running sessions. The saved desktop reference shows seven.
- The isolated interaction replay typed a draft, selected Kimi, switched project and worktree, dismissed the creation form, searched and selected an existing session, dismissed the picker with Escape and returned Home through the brand.
- The five-stage Inbox probe compared UI Automation bounds, screenshots and runtime receipts. The delayed-create probe used the dedicated P4 runtime and a disposable Git project with a linked worktree. [Inbox phases](../../../../tt-qa-temp/parity-p4/after/inbox-bug-1-3/inbox-regression-phases.png) · [Create phases](../../../../tt-qa-temp/parity-p4/after/delayed-create-phases.png) · [Create receipt](../../../../tt-qa-temp/parity-p4/after/delayed-create-state.json)
- All eight requested custom swatches occur in the unforced native capture, including 186,346 sidebar pixels and 14,068 user-bubble pixels. [Pixel counts](../../../../tt-qa-temp/parity-p4/after/custom-theme-pixels.json)

The 44 audit comparisons, seven Settings comparisons and focused regression evidence are in [the P4 after folder](../../../../tt-qa-temp/parity-p4/after/). The capture manifests record both source rectangles. [Audit manifest](../../../../tt-qa-temp/parity-p4/after/pair-findings-manifest.json) · [Settings manifest](../../../../tt-qa-temp/parity-p4/after/settings-p4-crops-manifest.json)
