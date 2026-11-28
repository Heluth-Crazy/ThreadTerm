# Native shell parity results

**125 of 126 findings fixed on `proto/parity-shell`.** Finding 09.04 retains a visible backdrop-blur difference. All nine shell bugs have fixes. The 126 links below open individual desktop/native comparisons. [All 30 state comparisons](<../../../../tt-qa-temp/parity-p2/after/>) · [Evidence manifest](<../../../../tt-qa-temp/parity-p2/after/pairing-manifest.json>).

The implementation is in `19a37602` and `5c2052e8`. The second commit is the source revision used for the final captures. The desktop reference is main at `1a679ff2`. The native binary SHA-256 is `c90e0c6b39ba48302c9ac25295cd62d12f2a8d7995bbd8349165919e942033ca`.

## Behavior checks

| Bug | Result | Verification |
|---|---|---|
| 1 · Projectless Git and Files | Fixed | Opening Git showed the folder prompt and exposed no staging or commit action. Choosing ThreadTerm-v3 explicitly from the folder list opened ThreadTerm-v3 · main. [Probe](<../../../../tt-qa-temp/parity-p2/after/behaviour/shell-scope-results.json>) |
| 2 · Run scope and in-place errors | Fixed | Lookup and start both showed a localized reason and Retry. A saved command removed after listing produced zero launches. Returning A → B → A rejects the original generation in the Rust tests. The empty lookup has its own message. [Probe](<../../../../tt-qa-temp/parity-p2/after/behaviour/run-failure-results.json>) · [Probe](<../../../../tt-qa-temp/parity-p2/after/behaviour/run-start-results.json>) · [Probe](<../../../../tt-qa-temp/parity-p2/after/behaviour/extra-shell-results.json>) |
| 3 · Menu collisions | Fixed | At 370 × 330 the menu fit between 8 px margins, and scrolling revealed its final action. A lower-edge click at normal size opened the whole menu above the pointer. [Probe](<../../../../tt-qa-temp/parity-p2/after/behaviour/menu-edge-results.json>) |
| 4 · Palette keyboard scrolling | Fixed | Posted Down and Up events moved the selected list item out of the original viewport and back. Both selected rows remained visible. [Probe](<../../../../tt-qa-temp/parity-p2/after/behaviour/palette-keyboard-results.json>) |
| 5 · Recent tabs and shortcuts | Fixed | Closing the first physical tab selected the previously visited terminal, skipping its neighbor. Four live keyboard transitions verified forward, reverse, and a new cycle after Control release. [Probe](<../../../../tt-qa-temp/parity-p2/after/behaviour/pane-focus-results.json>) · [Probe](<../../../../tt-qa-temp/parity-p2/after/behaviour/mru-keyboard-results.json>) |
| 6 · Real branch in the header | Fixed | The worktree selection displayed main. The header uses git.status and scopes asynchronous branch responses to the selected folder. [Probe](<../../../../tt-qa-temp/parity-p2/after/behaviour/shell-scope-results.json>) |
| 7 · Browser scope | Fixed | Two private loopback URLs verified reuse between sessions in the same folder, isolation across folders and restoration when returning to the first one. [Probe](<../../../../tt-qa-temp/parity-p2/after/behaviour/shell-scope-results.json>) |
| 8 · Focus after an overlay | Fixed | The same composer accepted new draft text after closing Settings. The WebView2 child also returned when Escape dismissed the palette. [Probe](<../../../../tt-qa-temp/parity-p2/after/behaviour/pane-focus-results.json>) · [Browser proof](<../../../../tt-qa-temp/parity-p2/after/frame/webview-results.json>) |
| 9 · Sidebar typing focus | Fixed | Sidebar chat selection placed the caret in the composer. An already focused workbench search kept accepting text after switching sessions. The private terminal’s stdin reader received the posted marker without an Enter key. [Probe](<../../../../tt-qa-temp/parity-p2/after/behaviour/pane-focus-results.json>) · [Probe](<../../../../tt-qa-temp/parity-p2/after/behaviour/terminal-focus-results.json>) |

## Window frame and validation

The restored window has a transparent gutter and rounded inner frame. The table uses five cold launches per mode at 1440 × 900. Each measured four seconds idle and twelve seconds scrolling, with no screenshots or automation during either timed interval. Values are the median of each run’s p50, p95, p99 and maximum frame-callback gaps, in milliseconds. [Timing data](<../../../../tt-qa-temp/parity-p2/after/frame/timings-without-capture.json>).

| Frame | Idle p50 / p95 / p99 / max | Scrolling p50 / p95 / p99 / max | Scrolling gaps over 33 ms, total |
|---|---|---|---:|
| Transparent | 15.4 / 30.3 / 31 / 31.5 | 15.4 / 30.3 / 31 / 31.5 | 0 |
| Opaque | 15.4 / 30.2 / 31 / 31.4 | 15.4 / 30.2 / 31.1 / 31.5 | 0 |

The rounded frame is retained. The screenshot-free runs had identical 15.4 ms median frame gaps and zero gaps over 33 ms in either mode. Scrolling p95 differed by 0.1 ms. Four idle gaps above 33 ms appeared across the ten transparent launches that used PrintWindow during the idle interval. None recurred in the five transparent launches that omitted capture from timing. Twenty additional alternating launches captured the frame edges during their idle sample. [Transparent-first series](<../../../../tt-qa-temp/parity-p2/after/frame/frame-results.csv>) · [Opaque-first series](<../../../../tt-qa-temp/parity-p2/after/frame/reversed-order/frame-results.csv>). The WebView2 child loaded a loopback page, hid beneath the palette and reappeared with the same HWND. The task island expanded from 240 × 36 to 420 × 228 without changing foreground-window identity. [WebView2](<../../../../tt-qa-temp/parity-p2/after/frame/webview-results.json>) · [Island](<../../../../tt-qa-temp/parity-p2/after/frame/island-results.json>).

- `cargo test -p threadterm-gpui-proto -- --test-threads=1` passed all 74 tests. [Native tests](<../../../../tt-qa-temp/parity-p2/after/validation/test.log>).
- `npm run check:fast -- --working-tree` passed all 14 checks, including 1,359 renderer tests. [Repository gate](<../../../../tt-qa-temp/parity-p2/after/validation/gate-final.log>).
- The private runner used the main release runtime, the p2 copy of the audit data and `\\.\pipe\tt-gpui-p2`. PrintWindow produced 22 light and eight dark state pairs at scale 1. All client captures are 1440 × 900 except the 1000 × 900 narrow case. The per-finding sheets show both crops at 2×. [Capture validation](<../../../../tt-qa-temp/parity-p2/after/capture-validity.json>).
- The live pane suite checked 15 transitions, including both split directions, group and chat pop-outs, MRU close, fullscreen, dismissal and text entry. [Probe](<../../../../tt-qa-temp/parity-p2/after/behaviour/pane-focus-results.json>).

## Reference differences

The scope picker lists registered project and worktree folders. An explicit folder selection belongs to the currently open session tab. The private process inventory contained no eligible idle session for the project-menu capture. Its conditional release action and memory label use live inventory. The native workbench has no public per-folder unsaved-editor query, so its private editor drafts cannot participate in catalogue confirmations. The selected-row and captured-state table below describes the audited actions. [Implementation decisions](questions-p2.md).

The all-window comparisons include nearby panels implemented in other scopes. The per-finding links identify the shell component being checked.

## Audit findings

### Sidebar and catalogue

| ID | Finding | Status | Result and comparison |
|---|---|---|---|
| 02.01 | sidebar canvas placement | Fixed (`5c2052e8`) | The 244 px sidebar starts at the inner frame and ends at x255. [Pair](<../../../../tt-qa-temp/parity-p2/after/02.01-02-sidebar-rest-pair.png>) |
| 02.02 | Home action on the brand mark | Fixed (`5c2052e8`) | The 18 px app mark and its labelled Home button use the desktop asset and open the landing page. [Pair](<../../../../tt-qa-temp/parity-p2/after/02.02-02-sidebar-rest-pair.png>) |
| 02.03 | top toolbar alignment | Fixed (`5c2052e8`) | The brand, collapse, bell and compose buttons sit in the 46 px top bar. [Pair](<../../../../tt-qa-temp/parity-p2/after/02.03-02-sidebar-rest-pair.png>) |
| 02.04 | primary navigation gutter | Fixed (`5c2052e8`) | Inbox and All Terminals use 212 × 28 px rows at x21. [Pair](<../../../../tt-qa-temp/parity-p2/after/02.04-02-sidebar-rest-pair.png>) |
| 02.05 | Inbox badge count | Fixed (`5c2052e8`) | The badge counts actionable inbox entries, including unread finished sessions under the desktop rules. [Pair](<../../../../tt-qa-temp/parity-p2/after/02.05-02-sidebar-rest-pair.png>) |
| 02.06 | project header segmented view | Fixed (`5c2052e8`) | The segmented Projects and Recent control changes the displayed list and remembers the choice. [Pair](<../../../../tt-qa-temp/parity-p2/after/02.06-02-sidebar-rest-pair.png>) |
| 02.07 | catalog scope/overflow control | Fixed (`5c2052e8`) | The ellipsis opens project visibility, sorting and automatic-settling preferences. It has a 20 × 28 px target. [Pair](<../../../../tt-qa-temp/parity-p2/after/02.07-02-sidebar-rest-pair.png>) |
| 02.08 | row-level new-terminal affordances | Fixed (`5c2052e8`) | The plus button appears on project and branch hover and opens terminal creation for the selected folder. [Hover proof](<../../../../tt-qa-temp/parity-p2/after/behaviour/extra-project-hover.png>) [Pair](<../../../../tt-qa-temp/parity-p2/after/02.08-02-sidebar-rest-pair.png>) |
| 02.09 | catalog row horizontal geometry | Fixed (`5c2052e8`) | Catalogue rows use the desktop outer gutter, 212 px width, 28 px height and hierarchy-specific padding. [Pair](<../../../../tt-qa-temp/parity-p2/after/02.09-02-sidebar-rest-pair.png>) |
| 02.10 | delegate fold beneath codex-chat-test5 | Fixed (`5c2052e8`) | The parent disclosure groups three finished delegates under codex-chat-test5. Expanding it reveals the children. [Pair](<../../../../tt-qa-temp/parity-p2/after/02.10-02-sidebar-rest-pair.png>) |
| 02.11 | visible session inventory | Fixed (`5c2052e8`) | The reference's expanded disclosures show Codex-chat-test6, codex-chat-test5 and the older session inventory in order. [Pair](<../../../../tt-qa-temp/parity-p2/after/02.11-02-sidebar-rest-pair.png>) |
| 02.12 | group status suffix | Fixed (`5c2052e8`) | Group members use their status dot and accessible status. The resting name has no extra text suffix. [Pair](<../../../../tt-qa-temp/parity-p2/after/02.12-02-sidebar-rest-pair.png>) |
| 02.13 | branch typography | Fixed (`5c2052e8`) | Branch names use 12 px regular monospaced text. [Pair](<../../../../tt-qa-temp/parity-p2/after/02.13-02-sidebar-rest-pair.png>) |
| 02.14 | footer identity versus runtime status | Fixed (`5c2052e8`) | The fixed footer shows the profile identity and Settings action. [Pair](<../../../../tt-qa-temp/parity-p2/after/02.14-02-sidebar-rest-pair.png>) |
| 03.01 | hover row action inventory | Fixed (`5c2052e8`) | The hovered session exposes Settle and More beside its title. [Pair](<../../../../tt-qa-temp/parity-p2/after/03.01-03-sidebar-hover-pair.png>) |
| 03.02 | hover settle button styling | Fixed (`5c2052e8`) | Settle uses the compact outlined hover button. [Pair](<../../../../tt-qa-temp/parity-p2/after/03.02-03-sidebar-hover-pair.png>) |
| 03.03 | hover row vertical position | Fixed (`5c2052e8`) | The selected session appears at y793 in the reference catalogue projection. [Pair](<../../../../tt-qa-temp/parity-p2/after/03.03-03-sidebar-hover-pair.png>) |
| 04.01 | Selected row after the pointer leaves | Fixed (`5c2052e8`) | The selected row keeps its fill when the pointer moves into the workspace. Both trailing quick actions disappear. [Pair](<../../../../tt-qa-temp/parity-p2/after/04.01-04-sidebar-selected-pair.png>) |

### Sidebar disclosure rows

| ID | Finding | Status | Result and comparison |
|---|---|---|---|
| 05.01 | expanded older-fold scroll anchoring | Fixed (`5c2052e8`) | Expanding older sessions retains the collapse control in view. The native capture puts it at y815 versus y804 on desktop. [Probe](<../../../../tt-qa-temp/parity-p2/after/behaviour/extra-shell-results.json>) [Pair](<../../../../tt-qa-temp/parity-p2/after/05.01-05-earlier-pair.png>) |
| 05.02 | older sessions label and indent | Fixed (`5c2052e8`) | The 212 × 28 px control has 63 px left padding and 12 px text. [Pair](<../../../../tt-qa-temp/parity-p2/after/05.02-05-earlier-pair.png>) |
| 06.01 | expanded other-branches viewport | Fixed (`5c2052e8`) | Expanding Other branches scrolls the named and deleted worktrees into view. [Pair](<../../../../tt-qa-temp/parity-p2/after/06.01-06-other-branches-pair.png>) |
| 06.02 | other-branches row indent | Fixed (`5c2052e8`) | The disclosure uses 45 px left padding and 12 px text in a 212 × 28 px row. [Pair](<../../../../tt-qa-temp/parity-p2/after/06.02-06-other-branches-pair.png>) |

### Settled shelf

| ID | Finding | Status | Result and comparison |
|---|---|---|---|
| 07.01 | settled row height | Fixed (`5c2052e8`) | Ten settled rows and the More row use 28 px each. [Pair](<../../../../tt-qa-temp/parity-p2/after/07.01-07-settled-pair.png>) |
| 07.02 | settled shelf top position | Fixed (`5c2052e8`) | The expanded shelf header is at (21,484), matching the desktop capture. [Pair](<../../../../tt-qa-temp/parity-p2/after/07.02-07-settled-pair.png>) |
| 07.03 | settled restore row geometry | Fixed (`5c2052e8`) | Each row reserves space for the right-hand 22 px restore button and uses 11.5 px age text. [Pair](<../../../../tt-qa-temp/parity-p2/after/07.03-07-settled-pair.png>) |

### Collapsed sidebar

| ID | Finding | Status | Result and comparison |
|---|---|---|---|
| 08.01 | collapsed workspace frame | Fixed (`5c2052e8`) | The collapsed workspace keeps the restored-window inset and rounded outline. [Pair](<../../../../tt-qa-temp/parity-p2/after/08.01-08-collapsed-pair.png>) |
| 08.02 | show-sidebar/header origin | Fixed (`5c2052e8`) | The show-sidebar and Back controls use the inner frame as their origin. [Pair](<../../../../tt-qa-temp/parity-p2/after/08.02-08-collapsed-pair.png>) |

### Sidebar session menu

| ID | Finding | Status | Result and comparison |
|---|---|---|---|
| 09.01 | viewport collision handling | Fixed (`5c2052e8`) | The anchored menu flips above a lower-edge pointer, clamps on both axes and scrolls in a short window. [Pair](<../../../../tt-qa-temp/parity-p2/after/09.01-09-session-menu-pair.png>) |
| 09.02 | menu width | Fixed (`5c2052e8`) | The menu is 280 px wide with 5 px inner padding and 270 px action rows. [Pair](<../../../../tt-qa-temp/parity-p2/after/09.02-09-session-menu-pair.png>) |
| 09.03 | menu row density | Fixed (`5c2052e8`) | Action rows are 24 px high. [Pair](<../../../../tt-qa-temp/parity-p2/after/09.03-09-session-menu-pair.png>) |
| 09.04 | menu material and shadow | Not fixed | Native matches the 92% material, 9 px radius, half-pixel edge and drop shadow. GPUI has no per-element backdrop blur, so underlying text is still sharper than in Electron. [Pair](<../../../../tt-qa-temp/parity-p2/after/09.04-09-session-menu-pair.png>) |
| 09.05 | extra Open action | Fixed (`5c2052e8`) | Copy path and Open directory lead the session actions. [Pair](<../../../../tt-qa-temp/parity-p2/after/09.05-09-session-menu-pair.png>) |
| 09.06 | extra Start group chat action | Fixed (`5c2052e8`) | Group creation is available in Details. The session menu follows the desktop inventory. [Pair](<../../../../tt-qa-temp/parity-p2/after/09.06-09-session-menu-pair.png>) |
| 09.07 | Export as Markdown | Fixed (`5c2052e8`) | Export as Markdown serializes the selected chat history and opens a save dialog. [Pair](<../../../../tt-qa-temp/parity-p2/after/09.07-09-session-menu-pair.png>) |
| 09.08 | Repair from native history | Fixed (`5c2052e8`) | Repair from native history uses the selected session and checks availability before repair. [Pair](<../../../../tt-qa-temp/parity-p2/after/09.08-09-session-menu-pair.png>) |

### Project menu

| ID | Finding | Status | Result and comparison |
|---|---|---|---|
| 10.01 | project menu overall geometry | Fixed (`5c2052e8`) | The project menu uses the shared 280 px frame. Its height follows available project actions and archived entries. [Pair](<../../../../tt-qa-temp/parity-p2/after/10.01-10-project-menu-pair.png>) |
| 10.02 | Open project page | Fixed (`5c2052e8`) | Open project page opens the overview for the clicked project. [Pair](<../../../../tt-qa-temp/parity-p2/after/10.02-10-project-menu-pair.png>) |
| 10.03 | Refresh directory status | Fixed (`5c2052e8`) | Refresh directory status reloads the status for the selected project. [Pair](<../../../../tt-qa-temp/parity-p2/after/10.03-10-project-menu-pair.png>) |
| 10.04 | Discover existing worktrees | Fixed (`5c2052e8`) | Discover worktrees opens a selection of discovered folders. [Pair](<../../../../tt-qa-temp/parity-p2/after/10.04-10-project-menu-pair.png>) |
| 10.05 | Move project up/down | Fixed (`5c2052e8`) | Move up and Move down use revision-aware catalogue ordering. [Pair](<../../../../tt-qa-temp/parity-p2/after/10.05-10-project-menu-pair.png>) |
| 10.06 | Stop idle sessions | Fixed (`5c2052e8`) | The copied audit project had zero eligible processes. A disposable project then exposed 停止空闲会话（1 · 88.9 MB）. Clicking the action released only its eligible session. [Positive pair](<../../../../tt-qa-temp/parity-p2/after/10.06-positive-stop-idle-pair.png>) · [Probe](<../../../../tt-qa-temp/parity-p2/after/behaviour/idle-project-results.json>) [Pair](<../../../../tt-qa-temp/parity-p2/after/10.06-10-project-menu-pair.png>) |
| 10.07 | Archive and Delete | Fixed (`5c2052e8`) | Archive and the separated red Delete open scoped confirmations and recheck affected sessions. The workbench draft limitation is described below. [Pair](<../../../../tt-qa-temp/parity-p2/after/10.07-10-project-menu-pair.png>) |
| 10.08 | Archived branches group | Fixed (`5c2052e8`) | Archived branches have individual Restore actions. [Pair](<../../../../tt-qa-temp/parity-p2/after/10.08-10-project-menu-pair.png>) |
| 10.09 | catalogue safety note | Fixed (`5c2052e8`) | The note explains that removing a catalogue entry retains files and agent CLI data. [Pair](<../../../../tt-qa-temp/parity-p2/after/10.09-10-project-menu-pair.png>) |

### Branch menu

| ID | Finding | Status | Result and comparison |
|---|---|---|---|
| 11.01 | branch menu overall geometry | Fixed (`5c2052e8`) | The branch menu uses the same 280 px frame and fits all visible actions. [Pair](<../../../../tt-qa-temp/parity-p2/after/11.01-11-branch-menu-pair.png>) |
| 11.02 | Open branch page | Fixed (`5c2052e8`) | Open branch page opens the selected worktree overview. [Pair](<../../../../tt-qa-temp/parity-p2/after/11.02-11-branch-menu-pair.png>) |
| 11.03 | Refresh directory status | Fixed (`5c2052e8`) | Refresh directory status reloads status for the clicked worktree. [Pair](<../../../../tt-qa-temp/parity-p2/after/11.03-11-branch-menu-pair.png>) |
| 11.04 | Archive branch | Fixed (`5c2052e8`) | Archive confirms the worktree and rechecks its session ownership before catalogue mutation. [Pair](<../../../../tt-qa-temp/parity-p2/after/11.04-11-branch-menu-pair.png>) |
| 11.05 | Delete branch catalogue entry | Fixed (`5c2052e8`) | The red Delete opens a confirmation for the selected worktree. Confirmed removal rechecks session membership. [Pair](<../../../../tt-qa-temp/parity-p2/after/11.05-11-branch-menu-pair.png>) |
| 11.06 | branch catalogue safety note | Fixed (`5c2052e8`) | The footer explains the effect of removal on catalogue entries and files. [Pair](<../../../../tt-qa-temp/parity-p2/after/11.06-11-branch-menu-pair.png>) |

### Window and session header

| ID | Finding | Status | Result and comparison |
|---|---|---|---|
| 12.01 | Window frame and corner treatment | Fixed (`5c2052e8`) | The restored window paints a 10 px transparent gutter around a 1420 × 880 px surface, a 10 px radius and a 1 px stroke. See the frame comparison below. [Pair](<../../../../tt-qa-temp/parity-p2/after/12.01-12-chat-header-pair.png>) |
| 12.02 | Bottom border under the session title bar | Fixed (`5c2052e8`) | A 1 px bottom rule at y56 separates the title bar and tab strip. [Pair](<../../../../tt-qa-temp/parity-p2/after/12.02-12-chat-header-pair.png>) |
| 12.03 | Width reserved for the session title and breadcrumb | Fixed (`5c2052e8`) | The session identity reserves a 200 px block starting at x305. [Pair](<../../../../tt-qa-temp/parity-p2/after/12.03-12-chat-header-pair.png>) |
| 12.04 | Opening configuration from the session title | Fixed (`5c2052e8`) | The session title is a labelled button that opens configuration. [Pair](<../../../../tt-qa-temp/parity-p2/after/12.04-12-chat-header-pair.png>) |
| 12.05 | Project breadcrumb navigation | Fixed (`5c2052e8`) | The project breadcrumb opens its own catalogue overview. [Pair](<../../../../tt-qa-temp/parity-p2/after/12.05-12-chat-header-pair.png>) |
| 12.06 | Branch name and its navigation target | Fixed (`5c2052e8`) | The branch button shows main from Git, includes the branch glyph, and opens the selected worktree. [Pair](<../../../../tt-qa-temp/parity-p2/after/12.06-12-chat-header-pair.png>) |
| 12.07 | Back target and availability | Fixed (`5c2052e8`) | The 30 × 28 px Back control names its destination. [Pair](<../../../../tt-qa-temp/parity-p2/after/12.07-12-chat-header-pair.png>) |
| 12.08 | Persistent group action beside the session title | Fixed (`5c2052e8`) | Flexible space follows the title. Group creation lives in Details. [Pair](<../../../../tt-qa-temp/parity-p2/after/12.08-12-chat-header-pair.png>) |
| 12.09 | Run button retains selected command, outcome and direct launch | Fixed (`5c2052e8`) | The split Run control shows the selected build command, previous exit status, play action and picker. [Pair](<../../../../tt-qa-temp/parity-p2/after/12.09-12-chat-header-pair.png>) |
| 12.10 | Background enclosing the five workspace tools | Fixed (`5c2052e8`) | Five tools share a 28 px rounded capsule. [Pair](<../../../../tt-qa-temp/parity-p2/after/12.10-12-chat-header-pair.png>) |
| 12.11 | Hit height of workspace-view buttons | Fixed (`5c2052e8`) | Tool targets are 24 px high inside the capsule. [Pair](<../../../../tt-qa-temp/parity-p2/after/12.11-12-chat-header-pair.png>) |
| 12.12 | Files tool glyph | Fixed (`5c2052e8`) | Files uses a folded-corner page glyph. [Pair](<../../../../tt-qa-temp/parity-p2/after/12.12-12-chat-header-pair.png>) |
| 12.13 | Agent changes tool glyph | Fixed (`5c2052e8`) | Agent Changes uses the stacked plus/minus glyph. [Pair](<../../../../tt-qa-temp/parity-p2/after/12.13-12-chat-header-pair.png>) |
| 12.14 | Divider before session details | Fixed (`5c2052e8`) | A 6 px gap separates the capsule and Details. [Pair](<../../../../tt-qa-temp/parity-p2/after/12.14-12-chat-header-pair.png>) |
| 12.15 | Minimize glyph stroke | Fixed (`5c2052e8`) | The minimize control paints a 10 × 1 px line. [Pair](<../../../../tt-qa-temp/parity-p2/after/12.15-12-chat-header-pair.png>) |
| 12.16 | Maximize glyph footprint | Fixed (`5c2052e8`) | The maximize control uses a 10 × 10 px outline. [Pair](<../../../../tt-qa-temp/parity-p2/after/12.16-12-chat-header-pair.png>) |
| 12.17 | Close glyph footprint | Fixed (`5c2052e8`) | The close control uses a 10 × 10 px glyph. [Pair](<../../../../tt-qa-temp/parity-p2/after/12.17-12-chat-header-pair.png>) |
| 12.18 | Caption controls relative to the restored frame | Fixed (`5c2052e8`) | The three 46 px caption targets align to the restored inner frame at y11. [Pair](<../../../../tt-qa-temp/parity-p2/after/12.18-12-chat-header-pair.png>) |
| 44.01 | 1000px identity and Run width allocation | Fixed (`5c2052e8`) | At 1000 px the title reserves 92 px and Run reserves 185 px. The live Git change-count badge can shift the tool group horizontally. [Pair](<../../../../tt-qa-temp/parity-p2/after/44.01-44-narrow-pair.png>) |

### Workspace tabs

| ID | Finding | Status | Result and comparison |
|---|---|---|---|
| 23.01 | Strip height above the pane | Fixed (`5c2052e8`) | The 43 px tab strip begins at (255,57) and meets the pane at y100. [Pair](<../../../../tt-qa-temp/parity-p2/after/23.01-23-tabs-pair.png>) |
| 23.02 | First tab inset within the pane | Fixed (`5c2052e8`) | The first tab starts at x275, a 20 px inset. [Pair](<../../../../tt-qa-temp/parity-p2/after/23.02-23-tabs-pair.png>) |
| 23.03 | Widths of three session tabs | Fixed (`5c2052e8`) | The three audited sessions measure 153 px each at native pixel precision. Long titles can grow to the 240 px cap. [Pair](<../../../../tt-qa-temp/parity-p2/after/23.03-23-tabs-pair.png>) |
| 23.04 | Inactive and active tab heights | Fixed (`5c2052e8`) | The first two tabs are 32 px tall. The active third tab is 33 px at (581,67). [Pair](<../../../../tt-qa-temp/parity-p2/after/23.04-23-tabs-pair.png>) |
| 23.05 | Concave shoulders of the selected tab | Fixed (`5c2052e8`) | The active tab paints two 8 × 9 px concave shoulders at its lower edge. [Pair](<../../../../tt-qa-temp/parity-p2/after/23.05-23-tabs-pair.png>) |
| 23.06 | Divider between adjacent inactive tabs | Fixed (`5c2052e8`) | Adjacent inactive tabs show a 1 px divider with an 8 px inset. [Pair](<../../../../tt-qa-temp/parity-p2/after/23.06-23-tabs-pair.png>) |
| 23.07 | Provider tile on a tab | Fixed (`5c2052e8`) | The leading provider tile measures 16 × 16 px. [Pair](<../../../../tt-qa-temp/parity-p2/after/23.07-23-tabs-pair.png>) |
| 23.08 | Space from provider tile to label | Fixed (`5c2052e8`) | The select target uses 9 px left padding and a 7 px tile-to-label gap. [Pair](<../../../../tt-qa-temp/parity-p2/after/23.08-23-tabs-pair.png>) |
| 23.09 | Close target of a session tab | Fixed (`5c2052e8`) | The first close target is 28 × 28 px at (398,69). [Pair](<../../../../tt-qa-temp/parity-p2/after/23.09-23-tabs-pair.png>) |
| 23.10 | New-tab hitbox | Fixed (`5c2052e8`) | New tab is a 28 × 28 px target at (749,69). [Pair](<../../../../tt-qa-temp/parity-p2/after/23.10-23-tabs-pair.png>) |
| 23.11 | Workspace actions button at end of strip | Fixed (`5c2052e8`) | The 28 × 28 px pane-actions button is at (1393,69). [Pair](<../../../../tt-qa-temp/parity-p2/after/23.11-23-tabs-pair.png>) |
| 24.01 | Hover fill on the inactive session tab | Fixed (`5c2052e8`) | An inactive tab gains the desktop hover fill while its close target remains available. [Pair](<../../../../tt-qa-temp/parity-p2/after/24.01-24-tab-hover-pair.png>) |
| 55.01 | Tab context menu · 关闭当前 | Fixed (`5c2052e8`) | Close current closes the selected menu tab and picks the most recently visited remaining tab. [Pair](<../../../../tt-qa-temp/parity-p2/after/55.01-55-tab-context-pair.png>) |
| 55.02 | Tab context menu · 关闭其他 | Fixed (`5c2052e8`) | Close others retains the clicked tab and cleans up associated pane and lease state. [Pair](<../../../../tt-qa-temp/parity-p2/after/55.02-55-tab-context-pair.png>) |
| 55.03 | Tab context menu · 关闭所有 | Fixed (`5c2052e8`) | Close all removes the tabs and closes their panes. [Pair](<../../../../tt-qa-temp/parity-p2/after/55.03-55-tab-context-pair.png>) |
| 56.01 | Pane actions · 全屏窗格 | Fixed (`5c2052e8`) | Fullscreen expands the target pane. Escape restores the previous layout. [Pair](<../../../../tt-qa-temp/parity-p2/after/56.01-56-pane-actions-pair.png>) |
| 56.02 | Pane actions · 左右拆分 | Fixed (`5c2052e8`) | Side by side opens two equal-width panes. [Pair](<../../../../tt-qa-temp/parity-p2/after/56.02-56-pane-actions-pair.png>) |
| 56.03 | Pane actions · 上下拆分 | Fixed (`5c2052e8`) | Stacked opens two equal-height panes. [Pair](<../../../../tt-qa-temp/parity-p2/after/56.03-56-pane-actions-pair.png>) |
| 56.04 | Pane actions · 弹出为浮窗 | Fixed (`5c2052e8`) | Pop out opens a separate same-process native window for the chosen chat or group. [Pair](<../../../../tt-qa-temp/parity-p2/after/56.04-56-pane-actions-pair.png>) |
| 56.05 | Pane actions · 结束会话进程 | Fixed (`5c2052e8`) | End session process uses the selected session and the destructive action styling. [Pair](<../../../../tt-qa-temp/parity-p2/after/56.05-56-pane-actions-pair.png>) |
| 56.06 | Pane actions · 关闭窗格 | Fixed (`5c2052e8`) | Close pane removes the selected split and preserves the other pane. A single-pane window disables the action. [Pair](<../../../../tt-qa-temp/parity-p2/after/56.06-56-pane-actions-pair.png>) |

### Run picker

| ID | Finding | Status | Result and comparison |
|---|---|---|---|
| 15.01 | popover frame | Fixed (`5c2052e8`) | The 360 px picker anchors beneath Run. Search and footer remain fixed around the list. [Pair](<../../../../tt-qa-temp/parity-p2/after/15.01-15-run-menu-pair.png>) |
| 15.02 | command search | Fixed (`5c2052e8`) | Search receives keyboard focus when the picker opens. The enclosing field is 21 px high. [Pair](<../../../../tt-qa-temp/parity-p2/after/15.02-15-run-menu-pair.png>) |
| 15.03 | catalog group headings | Fixed (`5c2052e8`) | Source groups have separate headings, including Node · threadterm-v3. [Pair](<../../../../tt-qa-temp/parity-p2/after/15.03-15-run-menu-pair.png>) |
| 15.04 | keyboard row navigation | Fixed (`5c2052e8`) | Up and Down change selection and scroll the corresponding row. Enter rechecks its captured scope. [Pair](<../../../../tt-qa-temp/parity-p2/after/15.04-15-run-menu-pair.png>) |
| 15.05 | New command action | Fixed (`5c2052e8`) | New command opens the command editor for the current folder. [Pair](<../../../../tt-qa-temp/parity-p2/after/15.05-15-run-menu-pair.png>) |
| 15.06 | Open Run view action | Fixed (`5c2052e8`) | Open Run view opens the scoped Run panel. [Pair](<../../../../tt-qa-temp/parity-p2/after/15.06-15-run-menu-pair.png>) |

### Session details

| ID | Finding | Status | Result and comparison |
|---|---|---|---|
| 22.01 | details panel frame | Fixed (`5c2052e8`) | Details uses the right-hand panel from the end of the tab strip to the inner bottom edge. [Pair](<../../../../tt-qa-temp/parity-p2/after/22.01-22-session-details-pair.png>) |
| 22.02 | active Details switch | Fixed (`5c2052e8`) | The active Info button remains inside the header tool group. [Pair](<../../../../tt-qa-temp/parity-p2/after/22.02-22-session-details-pair.png>) |
| 22.03 | details header | Fixed (`5c2052e8`) | The panel header contains its title and a compact close control. [Pair](<../../../../tt-qa-temp/parity-p2/after/22.03-22-session-details-pair.png>) |
| 22.04 | session information spacing | Fixed (`5c2052e8`) | The information block shows state, session name, folder and the configuration action with matching insets. [Pair](<../../../../tt-qa-temp/parity-p2/after/22.04-22-session-details-pair.png>) |
| 22.05 | organization controls | Fixed (`5c2052e8`) | Pin, Bookmark and Archive form three 52 px vertical icon-and-label cards with 6 px gaps. [Pair](<../../../../tt-qa-temp/parity-p2/after/22.05-22-session-details-pair.png>) |
| 22.06 | Intent control | Fixed (`5c2052e8`) | Intent is a single full-width combo box. [Pair](<../../../../tt-qa-temp/parity-p2/after/22.06-22-session-details-pair.png>) |
| 22.07 | archive disabled semantics | Fixed (`5c2052e8`) | Archive exposes an actual disabled button on a live session and explains when it becomes available. [Pair](<../../../../tt-qa-temp/parity-p2/after/22.07-22-session-details-pair.png>) |
| 22.08 | fullscreen control | Fixed (`5c2052e8`) | Fullscreen is a full-width action under View. [Pair](<../../../../tt-qa-temp/parity-p2/after/22.08-22-session-details-pair.png>) |
| 22.09 | planned documents | Fixed (`5c2052e8`) | Planned documents shows the count, helper text and Add document action. [Pair](<../../../../tt-qa-temp/parity-p2/after/22.09-22-session-details-pair.png>) |
| 22.10 | Start group from chat | Fixed (`5c2052e8`) | Start group from chat uses the selected chat and a full-width button. [Pair](<../../../../tt-qa-temp/parity-p2/after/22.10-22-session-details-pair.png>) |

### Command palette

| ID | Finding | Status | Result and comparison |
|---|---|---|---|
| 40.01 | palette dialog | Fixed (`5c2052e8`) | The 620 × 466 px dialog is centered horizontally at (410,225) with 14 px corners. [Pair](<../../../../tt-qa-temp/parity-p2/after/40.01-40-palette-pair.png>) |
| 40.02 | command input | Fixed (`5c2052e8`) | The 54 px input header places 20 px text at x428. [Pair](<../../../../tt-qa-temp/parity-p2/after/40.02-40-palette-pair.png>) |
| 40.03 | result viewport | Fixed (`5c2052e8`) | The 620 × 380 px results viewport starts at (410,279). [Pair](<../../../../tt-qa-temp/parity-p2/after/40.03-40-palette-pair.png>) |
| 40.04 | First command before entering a query | Fixed (`5c2052e8`) | The first 593 × 34 px row is the selected Design Mode command, with its pencil icon. The native browser has no annotation host. [Pair](<../../../../tt-qa-temp/parity-p2/after/40.04-40-palette-pair.png>) |
| 40.05 | backdrop dim | Fixed (`5c2052e8`) | The scrim uses 12% black. The light workspace samples RGB (224,224,224) in both captures. [Pair](<../../../../tt-qa-temp/parity-p2/after/40.05-40-palette-pair.png>) |
| 40.06 | selected command fill | Fixed (`5c2052e8`) | The selected row uses the light system blue. The unavailable first command dims that fill, as on desktop. [Pair](<../../../../tt-qa-temp/parity-p2/after/40.06-40-palette-pair.png>) |
| 51.01 | Active command against the dark menu | Fixed (`5c2052e8`) | The dark selected row uses system blue at half opacity. The comparison records the sampled native and desktop colors below. [Pair](<../../../../tt-qa-temp/parity-p2/after/51.01-51-dark-palette-pair.png>) |

### Bell popover

| ID | Finding | Status | Result and comparison |
|---|---|---|---|
| 41.01 | notification popover | Fixed (`5c2052e8`) | The 340 × 452 px notification popover opens at (8,54) with 9 px corners. [Pair](<../../../../tt-qa-temp/parity-p2/after/41.01-41-bell-pair.png>) |
| 41.02 | notification header | Fixed (`5c2052e8`) | The 45 px header uses a 13 px title and a labelled close button. [Pair](<../../../../tt-qa-temp/parity-p2/after/41.02-41-bell-pair.png>) |
| 41.03 | notification list density | Fixed (`5c2052e8`) | The 360 px list begins at y104. Each row has a fixed 55 px height, a title and a metadata line. [Pair](<../../../../tt-qa-temp/parity-p2/after/41.03-41-bell-pair.png>) |
| 41.04 | notification footer | Fixed (`5c2052e8`) | The 37 px footer stays below the scrollable list. [Pair](<../../../../tt-qa-temp/parity-p2/after/41.04-41-bell-pair.png>) |
| 41.05 | notification footer action 1 | Fixed (`5c2052e8`) | Mark all as read is a 24 px button in the footer. [Pair](<../../../../tt-qa-temp/parity-p2/after/41.05-41-bell-pair.png>) |
| 41.06 | unread indicator colour | Fixed (`5c2052e8`) | Unread notifications use the orange #ff9500 dot. [Pair](<../../../../tt-qa-temp/parity-p2/after/41.06-41-bell-pair.png>) |
| 41.07 | notification close affordance | Fixed (`5c2052e8`) | The header has a separate close button with a 12 px X. [Pair](<../../../../tt-qa-temp/parity-p2/after/41.07-41-bell-pair.png>) |
| 41.08 | Time zone used for notifications | Fixed (`5c2052e8`) | Timestamps convert the saved instant to the Windows local time zone. [Pair](<../../../../tt-qa-temp/parity-p2/after/41.08-41-bell-pair.png>) |

### Session header menu

| ID | Finding | Status | Result and comparison |
|---|---|---|---|
| 46.01 | more-actions menu | Fixed (`5c2052e8`) | The 208 × 82 px menu opens at the right edge with 9 px corners. [Pair](<../../../../tt-qa-temp/parity-p2/after/46.01-46-more-menu-pair.png>) |
| 46.02 | Initial menu selection | Fixed (`5c2052e8`) | Configuration starts selected with the light system blue fill. [Pair](<../../../../tt-qa-temp/parity-p2/after/46.02-46-more-menu-pair.png>) |
| 46.03 | Open the session worktree from More | Fixed (`5c2052e8`) | The Worktree entry opens the selected session's folder view. [Pair](<../../../../tt-qa-temp/parity-p2/after/46.03-46-more-menu-pair.png>) |

### Toolbar tooltip

| ID | Finding | Status | Result and comparison |
|---|---|---|---|
| 45.01 | Files tooltip anchor placement | Fixed (`5c2052e8`) | The Files tooltip is centered under the measured button with a 6 px gap. [Pair](<../../../../tt-qa-temp/parity-p2/after/45.01-45-tooltip-pair.png>) |
| 45.02 | Files tooltip card metrics and material | Fixed (`5c2052e8`) | The tooltip uses a 26 px card, 4 × 8 px padding, 6 px radius, translucent menu fill, edge and shadow. [Pair](<../../../../tt-qa-temp/parity-p2/after/45.02-45-tooltip-pair.png>) |

The selected dark palette row at (750,325) samples `#185594` on desktop and `#195695` on native. [Dark palette](<../../../../tt-qa-temp/parity-p2/after/51.01-51-dark-palette-pair.png>).
