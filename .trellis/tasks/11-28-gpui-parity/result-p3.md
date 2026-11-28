# P3 workbench parity

Branch `proto/parity-workbench` · implementation `1e603cc290` · all 66 reported findings fixed.

All three reported defects are fixed. The 66 comparisons use the original desktop reference and new 1440 × 900, 96 DPI PrintWindow captures on the private P3 desktop. Each pair uses the same magnification on both sides. [Comparison manifest](<../../../../tt-qa-temp/parity-p3/after/manifest.json>)

| Finding | Desktop element | Outcome | Implementation and evidence |
| --- | --- | --- | --- |
| 13.01 | terminal canvas extent | Fixed (`1e603cc290`) | The terminal occupies the inset 1174 × 789 workspace. [Pair](<../../../../tt-qa-temp/parity-p3/after/13.01-13-terminal-pair.png>) |
| 13.02 | output host padding | Fixed (`1e603cc290`) | The output host reserves 16 px horizontally and 10 px vertically. [Pair](<../../../../tt-qa-temp/parity-p3/after/13.02-13-terminal-pair.png>) |
| 13.03 | terminal monospace output | Fixed (`1e603cc290`) | Recorded output renders in 13 px Cascadia Code at its recorded grid width. [Pair](<../../../../tt-qa-temp/parity-p3/after/13.03-13-terminal-pair.png>) |
| 13.04 | archived terminal status bar | Fixed (`1e603cc290`) | A 44 px ended-session bar shows saved-output status and the localized rerun action. [Pair](<../../../../tt-qa-temp/parity-p3/after/13.04-13-terminal-pair.png>) |
| 13.05 | prompt/output cadence | Fixed (`1e603cc290`) | The Windows banner, full command and final prompt appear at 20 px grid cadence. [Pair](<../../../../tt-qa-temp/parity-p3/after/13.05-13-terminal-pair.png>) |
| 16.01 | panel frame | Fixed (`1e603cc290`) | The Files panel measures 304 × 832 at 1125, 57. [Pair](<../../../../tt-qa-temp/parity-p3/after/16.01-16-files-pair.png>) |
| 16.02 | active Files switch | Fixed (`1e603cc290`) | The active Files switch is icon-only, 30 × 24 at 1030, 22. Its neighbors retain their positions. [Pair](<../../../../tt-qa-temp/parity-p3/after/16.02-16-files-pair.png>) |
| 16.03 | Open external file | Fixed (`1e603cc290`) | The header opens a native file picker and registers the selected external file for read-only viewing. [Pair](<../../../../tt-qa-temp/parity-p3/after/16.03-16-files-pair.png>) |
| 16.04 | New file | Fixed (`1e603cc290`) | New file created an empty file through the scoped filesystem service. [Pair](<../../../../tt-qa-temp/parity-p3/after/16.04-16-files-pair.png>) |
| 16.05 | New folder | Fixed (`1e603cc290`) | New folder created an empty directory under the selected parent using the same path checks. [Pair](<../../../../tt-qa-temp/parity-p3/after/16.05-16-files-pair.png>) |
| 16.06 | Collapse all | Fixed (`1e603cc290`) | Collapse all clears expanded directories and rebuilds the tree. [Pair](<../../../../tt-qa-temp/parity-p3/after/16.06-16-files-pair.png>) |
| 16.07 | tree start and inset | Fixed (`1e603cc290`) | The first 26 px row begins six pixels inside the body. [Pair](<../../../../tt-qa-temp/parity-p3/after/16.07-16-files-pair.png>) |
| 16.08 | tree accessibility model | Fixed (`1e603cc290`) | UI Automation exposes the tree, item names, nesting levels and directory expansion. [Pair](<../../../../tt-qa-temp/parity-p3/after/16.08-16-files-pair.png>) |
| 16.09 | panel resize hit target | Fixed (`1e603cc290`) | The splitter has a 12 px target, pointer and keyboard resizing, double-click reset and window-leave cancellation. [Pair](<../../../../tt-qa-temp/parity-p3/after/16.09-16-files-pair.png>) |
| 17.01 | file destination | Fixed (`1e603cc290`) | Opening README.md puts the file in the main workspace. [Pair](<../../../../tt-qa-temp/parity-p3/after/17.01-17-file-open-pair.png>) |
| 17.02 | Files navigation persistence | Fixed (`1e603cc290`) | The right Files tree stays available while the document is open. [Pair](<../../../../tt-qa-temp/parity-p3/after/17.02-17-file-open-pair.png>) |
| 17.03 | Back control | Fixed (`1e603cc290`) | The file tab and document toolbar replace the old side-panel Back route. [Pair](<../../../../tt-qa-temp/parity-p3/after/17.03-17-file-open-pair.png>) |
| 17.04 | editor toolbar placement | Fixed (`1e603cc290`) | The breadcrumb, mode controls and file actions share the 38 px document toolbar. [Pair](<../../../../tt-qa-temp/parity-p3/after/17.04-17-file-open-pair.png>) |
| 17.05 | Source versus Preview choice | Fixed (`1e603cc290`) | Source and Preview switch between the editable document and its formatted view. [Pair](<../../../../tt-qa-temp/parity-p3/after/17.05-17-file-open-pair.png>) |
| 17.06 | README rendering | Fixed (`1e603cc290`) | README.md renders headings, code, links and a table. The 38 px development-address footer sits below the preview. [Pair](<../../../../tt-qa-temp/parity-p3/after/17.06-17-file-open-pair.png>) |
| 17.07 | close semantics | Fixed (`1e603cc290`) | The file tab has its own 28 px close target and leaves navigation open. [Pair](<../../../../tt-qa-temp/parity-p3/after/17.07-17-file-open-pair.png>) |
| 17.08 | File history | Fixed (`1e603cc290`) | File history loads commits for the open path and opens the selected revision diff. [Pair](<../../../../tt-qa-temp/parity-p3/after/17.08-17-file-open-pair.png>) |
| 17.09 | Pin document | Fixed (`1e603cc290`) | Pin and unpin updated the session documents through the backend and the action changed from 添加到计划与文档（会话详情） to 从计划与文档中移除. [Pair](<../../../../tt-qa-temp/parity-p3/after/17.09-17-file-open-pair.png>) |
| 17.10 | Comment on file | Fixed (`1e603cc290`) | The comment action persists scoped, revisioned file notes and line comments. A saved note survived reopening the app and was then deleted. [Pair](<../../../../tt-qa-temp/parity-p3/after/17.10-17-file-open-pair.png>) |
| 17.11 | Send file to Agent | Fixed (`1e603cc290`) | The recipient picker attaches a removable file or range to the chosen chat. The chip survives reopening, can be removed before sending, and uses the desktop context envelope. [Lifecycle](<../../../../tt-qa-temp/parity-p3/after/file-context-lifecycle.png>) [Pair](<../../../../tt-qa-temp/parity-p3/after/17.11-17-file-open-pair.png>) |
| 17.12 | Reveal in Source Control | Fixed (`1e603cc290`) | The folder button reveals the file in Windows Explorer, following the desktop tooltip and handler. [Pair](<../../../../tt-qa-temp/parity-p3/after/17.12-17-file-open-pair.png>) |
| 18.01 | search panel frame | Fixed (`1e603cc290`) | The body measures 303 × 789 at 1126, 100. [Pair](<../../../../tt-qa-temp/parity-p3/after/18.01-18-search-pair.png>) |
| 18.02 | query control | Fixed (`1e603cc290`) | The query field has the measured 32 px control height and rounded border. [Pair](<../../../../tt-qa-temp/parity-p3/after/18.02-18-search-pair.png>) |
| 18.03 | search option targets | Fixed (`1e603cc290`) | Case, whole-word and regex targets each measure 24 × 22. [Pair](<../../../../tt-qa-temp/parity-p3/after/18.03-18-search-pair.png>) |
| 18.04 | include/exclude fields | Fixed (`1e603cc290`) | The include and exclude controls each have a 30 px field and the measured gap. [Pair](<../../../../tt-qa-temp/parity-p3/after/18.04-18-search-pair.png>) |
| 18.05 | result path composition | Fixed (`1e603cc290`) | Each file heading lays out basename, truncated parent and count separately. [Pair](<../../../../tt-qa-temp/parity-p3/after/18.05-18-search-pair.png>) |
| 18.06 | result row pitch | Fixed (`1e603cc290`) | The group pitch is 26 px and match rows are 24 px. [Pair](<../../../../tt-qa-temp/parity-p3/after/18.06-18-search-pair.png>) |
| 18.07 | result accessibility | Fixed (`1e603cc290`) | The results tree exposes named, expandable file items and line/preview text for hits. [Pair](<../../../../tt-qa-temp/parity-p3/after/18.07-18-search-pair.png>) |
| 18.08 | result context menu | Fixed (`1e603cc290`) | File and match menus open with right-click or the keyboard Menu key or Shift+F10. Reveal opens the corresponding hierarchy in Files. [Pair](<../../../../tt-qa-temp/parity-p3/after/18.08-18-search-pair.png>) |
| 19.01 | Changes/Branch scope | Fixed (`1e603cc290`) | Changes and Branch switch between working changes and committed branch comparison. [Pair](<../../../../tt-qa-temp/parity-p3/after/19.01-19-source-control-pair.png>) |
| 19.02 | branch toolbar | Fixed (`1e603cc290`) | The toolbar groups the branch selector, remote actions and tracking counts. [Pair](<../../../../tt-qa-temp/parity-p3/after/19.02-19-source-control-pair.png>) |
| 19.03 | Fetch | Fixed (`1e603cc290`) | Fetch invokes the scoped git fetch request. [Pair](<../../../../tt-qa-temp/parity-p3/after/19.03-19-source-control-pair.png>) |
| 19.04 | Pull | Fixed (`1e603cc290`) | Pull shows the behind count and uses the preview and confirmation flow. [Pair](<../../../../tt-qa-temp/parity-p3/after/19.04-19-source-control-pair.png>) |
| 19.05 | Push or Publish | Fixed (`1e603cc290`) | Push or Publish follows the presence of an upstream and shows the ahead count. [Pair](<../../../../tt-qa-temp/parity-p3/after/19.05-19-source-control-pair.png>) |
| 19.06 | commit composition | Fixed (`1e603cc290`) | The 85 px commit composition contains the message field and a split action. Staged paths and the exact next commit count appear below it. [Pair](<../../../../tt-qa-temp/parity-p3/after/19.06-19-source-control-pair.png>) |
| 19.07 | More commit actions | Fixed (`1e603cc290`) | The split menu includes the commit variants and guarded amend flow. [Pair](<../../../../tt-qa-temp/parity-p3/after/19.07-19-source-control-pair.png>) |
| 19.08 | file selection | Fixed (`1e603cc290`) | Group and per-file selection support staged subsets. Selected commit requests carry path identity and HEAD/index guards. [Pair](<../../../../tt-qa-temp/parity-p3/after/19.08-19-source-control-pair.png>) |
| 19.09 | Review changes | Fixed (`1e603cc290`) | The modified-files group opens the review configuration. [Pair](<../../../../tt-qa-temp/parity-p3/after/19.09-19-source-control-pair.png>) |
| 19.10 | change row composition | Fixed (`1e603cc290`) | Virtualized 26 px rows show basename, parent, status/stat and hover actions. [Pair](<../../../../tt-qa-temp/parity-p3/after/19.10-19-source-control-pair.png>) |
| 19.11 | change row accessibility | Fixed (`1e603cc290`) | The list exposes named file items, checkboxes and named actions to UI Automation. [Pair](<../../../../tt-qa-temp/parity-p3/after/19.11-19-source-control-pair.png>) |
| 19.12 | Commit history | Fixed (`1e603cc290`) | The history action loads commits, changed files, then a per-file diff. [Pair](<../../../../tt-qa-temp/parity-p3/after/19.12-19-source-control-pair.png>) |
| 19.13 | Stash changes | Fixed (`1e603cc290`) | Stash changes opens the message/options form and routes to the scoped stash service. [Pair](<../../../../tt-qa-temp/parity-p3/after/19.13-19-source-control-pair.png>) |
| 19.14 | More Source Control actions | Fixed (`1e603cc290`) | The overflow menu opens additional Git workflows including recent operations and their available undo actions. [Pair](<../../../../tt-qa-temp/parity-p3/after/19.14-19-source-control-pair.png>) |
| 20.01 | active Agent Changes switch | Fixed (`1e603cc290`) | The active Agent Changes switch is icon-only, 30 × 24 at 1146, 22. [Pair](<../../../../tt-qa-temp/parity-p3/after/20.01-20-agent-changes-pair.png>) |
| 20.02 | session selector | Fixed (`1e603cc290`) | The worktree selector lists scoped sessions and loads the selected session’s checkpoints. [Pair](<../../../../tt-qa-temp/parity-p3/after/20.02-20-agent-changes-pair.png>) |
| 20.03 | Review with agent | Fixed (`1e603cc290`) | The header opens review setup with scope and installed agent selection. [Pair](<../../../../tt-qa-temp/parity-p3/after/20.03-20-agent-changes-pair.png>) |
| 20.04 | manual Checkpoint | Fixed (`1e603cc290`) | The empty state offers a manual checkpoint for the selected session. [Pair](<../../../../tt-qa-temp/parity-p3/after/20.04-20-agent-changes-pair.png>) |
| 20.05 | change-scope explanation | Fixed (`1e603cc290`) | The panel explains that any edit in the worktree since the checkpoint counts. [Pair](<../../../../tt-qa-temp/parity-p3/after/20.05-20-agent-changes-pair.png>) |
| 20.06 | checkpoint capture guidance | Fixed (`1e603cc290`) | The empty panel explains automatic checkpoint capture before chat turns and agent terminals. [Pair](<../../../../tt-qa-temp/parity-p3/after/20.06-20-agent-changes-pair.png>) |
| 21.01 | panel frame | Fixed (`1e603cc290`) | The Browser panel uses the desktop width fraction, inset, and height. [Pair](<../../../../tt-qa-temp/parity-p3/after/21.01-21-browser-pair.png>) |
| 21.02 | panel header versus browser toolbar | Fixed (`1e603cc290`) | The 43 px panel header remains above a separate 38 px browser toolbar. [Pair](<../../../../tt-qa-temp/parity-p3/after/21.02-21-browser-pair.png>) |
| 21.03 | blank-page Back | Fixed (`1e603cc290`) | An empty tab reserves its leading inset and hides Back. [Pair](<../../../../tt-qa-temp/parity-p3/after/21.03-21-browser-pair.png>) |
| 21.04 | blank-page Forward | Fixed (`1e603cc290`) | Forward is available once a page is loaded. [Pair](<../../../../tt-qa-temp/parity-p3/after/21.04-21-browser-pair.png>) |
| 21.05 | blank-page Reload | Fixed (`1e603cc290`) | Reload is available once a page is loaded. [Pair](<../../../../tt-qa-temp/parity-p3/after/21.05-21-browser-pair.png>) |
| 21.06 | address field | Fixed (`1e603cc290`) | The omnibox follows the desktop width, pill treatment, globe and focus state. [Pair](<../../../../tt-qa-temp/parity-p3/after/21.06-21-browser-pair.png>) |
| 21.07 | blank-page developer tools | Fixed (`1e603cc290`) | Developer tools appear on a loaded page. [Pair](<../../../../tt-qa-temp/parity-p3/after/21.07-21-browser-pair.png>) |
| 21.08 | blank-page external open | Fixed (`1e603cc290`) | Open in browser appears on a loaded page. [Pair](<../../../../tt-qa-temp/parity-p3/after/21.08-21-browser-pair.png>) |
| 21.09 | close placement | Fixed (`1e603cc290`) | Close belongs to the panel header. [Pair](<../../../../tt-qa-temp/parity-p3/after/21.09-21-browser-pair.png>) |
| 21.10 | empty start illustration | Fixed (`1e603cc290`) | The empty state uses the desktop sentence and its 18 px horizontal and 24 px vertical insets. [Pair](<../../../../tt-qa-temp/parity-p3/after/21.10-21-browser-pair.png>) |
| 48.01 | panel surface color | Fixed (`1e603cc290`) | The native Files panel uses the desktop dark surface, #232325. [Pair](<../../../../tt-qa-temp/parity-p3/after/48.01-48-dark-files-pair.png>) |
| 52.01 | Cursor painted on archived output | Fixed (`1e603cc290`) | Saved terminal output ends at the final prompt with the input cursor hidden. [Pair](<../../../../tt-qa-temp/parity-p3/after/52.01-52-dark-terminal-pair.png>) |

## Regression checks

- Correcting an invalid regular expression immediately shows 正在搜索『ThreadTerm』. Superseded requests cannot overwrite a newer result or error. [Three captured states](<../../../../tt-qa-temp/parity-p3/after/search-regex-recovery.png>)
- The disposable index contained .gitignore and .maintenance/issue-42-affected.txt. Both names and a count of two appeared before commit. Selecting .gitignore changed the action to 提交所选 and the count to one. [Staged selection](<../../../../tt-qa-temp/parity-p3/after/staged-commit-selection.png>)
- The splitter accepts mouse and keyboard input, resets independently for each view and cancels the drag on window exit. The recorded divider coordinate stayed constant on reentry with the left button still down. [Resize sequence](<../../../../tt-qa-temp/parity-p3/after/divider-resize-reset.png>) · [Window-leave trace](<../../../../tt-qa-temp/parity-p3/after/divider-leave-result.json>)

## Validation

| Command or probe | Result |
| --- | --- |
| `cargo test -p threadterm-workbench -- --test-threads=1` | 33 passed |
| `cargo test -p threadterm-gpui-proto -- --test-threads=1` | 44 passed |
| `cargo test -p threadterm-terminal -- --test-threads=1` | 12 passed |
| `cargo test -p threadterm-protocol -- --test-threads=1` | 1 passed |
| `cargo build -p threadterm-gpui-proto` | Passed. Captures used the copy taken under the shared build lock. |
| `npm run check:fast -- --working-tree` | 14 of 14 steps passed. |
| Image verification | All 66 pairs decoded and matched their source pixels, crop geometry, capture size, DPI and native SHA-256. Includes light surfaces plus dark Files and terminal. |
| Browser hover | The loaded loopback page moved below the tooltip. [Pixel measurement](<../../../../tt-qa-temp/parity-p3/after/browser-tooltip-band.json>) |
| Terminal replay | The archived 152 × 44 grid preserves the saved transcript. [Transcript and cursor measurements](<../../../../tt-qa-temp/parity-p3/after/terminal-after-check.json>) |
| Runtime actions | Through the UI, a comment survived reopening and was deleted, a manual checkpoint reached ready, and Rerun opened a new cmd.exe in the copied worktree. [Backend records](<../../../../tt-qa-temp/parity-p3/after/runtime-actions.json>) |

Remote Git actions and paid agent review were verified through their UI and request contracts. The fixture used a private index and the original checkout was read-only. The native Markdown table fills the preview width, and Windows text rasterization produces small glyph differences. The ready checkpoint reported 28 skipped paths under the runtime’s snapshot bounds. The scoped live actions report also records the earlier long-path failure. See [decisions](questions-p3.md) and [validation notes](validation-p3.md).
