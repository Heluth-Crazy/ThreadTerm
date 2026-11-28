# P1 chat parity results

Branch `proto/parity-chat`. **85 fixed, 2 partially fixed, 9 behavior bugs fixed.** The last column links the original desktop crop and the corresponding native control, shown side by side at 2×. The two partial findings retain differences in the shared shell.

The evidence covers 20 native PrintWindow frames at 1440 × 900 and 100% scaling, including dark states 47, 49, 50 and 53. [Full-frame comparisons](<../../../../tt-qa-temp/parity-p1/after/>) · [Individual comparisons](<../../../../tt-qa-temp/parity-p1/after/by-id/>) · [Crop coordinates and anchors](<../../../../tt-qa-temp/parity-p1/after/by-id/regions.json>).

## Connection and Codex status

| Finding | Detail | Result | Evidence |
|---|---|---|---|
| 12.19 | Disconnected chat diagnostic | Fixed (ee7cc6d0) | [12.19 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/12.19-pair.png>) |
| 12.20 | Reconnect from the failed thread | Fixed (f24c290c) | [12.20 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/12.20-pair.png>) |
| 12.21 | Inline Codex status and subscription card | Fixed (f24c290c) | [12.21 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/12.21-pair.png>) |
| 12.22 | Usage windows and reset times | Fixed (f24c290c) | [12.22 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/12.22-pair.png>) |

## Group room

| Finding | Detail | Result | Evidence |
|---|---|---|---|
| 14.01 | group rename trigger | Partial (f24c290c). The rename control fills the group header. Its native box measures 978 × 22 px against 960 × 22 px on desktop. The shared shell gives the group a wider pane. | [14.01 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/14.01-pair.png>) |
| 14.02 | @codex open-chat button | Fixed (f24c290c) | [14.02 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/14.02-pair.png>) |
| 14.03 | recipient chip | Fixed (f24c290c) | [14.03 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/14.03-pair.png>) |
| 14.04 | add recipient | Fixed (f24c290c) | [14.04 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/14.04-pair.png>) |
| 14.05 | message input | Fixed (f24c290c) | [14.05 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/14.05-pair.png>) |
| 14.06 | desktop session chrome above group | Fixed (5a3376eb) | [14.06 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/14.06-pair.png>) |
| 14.07 | attachment control | Fixed (5a3376eb) | [14.07 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/14.07-pair.png>) |
| 14.08 | send control | Fixed (5a3376eb) | [14.08 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/14.08-pair.png>) |

## Activity and completed replies

| Finding | Detail | Result | Evidence |
|---|---|---|---|
| 27.01 | Completed fold’s tool summary | Fixed (d1bd926e) | [27.01 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/27.01-pair.png>) |
| 27.02 | Expanded activity state label | Fixed (d1bd926e) | [27.02 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/27.02-pair.png>) |
| 27.03 | Inset from step rail to thinking/file glyphs | Fixed (f24c290c) | [27.03 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/27.03-pair.png>) |
| 27.04 | Thinking step title and content | Fixed (f24c290c) | [27.04 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/27.04-pair.png>) |
| 27.05 | Tool call name and argument | Fixed (f24c290c) | [27.05 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/27.05-pair.png>) |
| 27.06 | Read-tool glyph | Fixed (f24c290c) | [27.06 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/27.06-pair.png>) |
| 27.07 | Inspecting a single tool invocation | Fixed (f24c290c) | [27.07 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/27.07-pair.png>) |
| 27.08 | Collapse tools from the end of the list | Fixed (f24c290c) | [27.08 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/27.08-pair.png>) |
| 29.01 | Location of an answered approval | Fixed (f24c290c) | [29.01 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/29.01-pair.png>) |
| 29.02 | Text retained after answering | Fixed (f24c290c) | [29.02 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/29.02-pair.png>) |
| 29.03 | Leading mark on the resolved approval row | Fixed (f24c290c) | [29.03 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/29.03-pair.png>) |
| 30.01 | Placement and form of the copy action | Fixed (f24c290c) | [30.01 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/30.01-pair.png>) |
| 30.02 | Forking a session from a specific reply | Fixed (f24c290c) | [30.02 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/30.02-pair.png>) |
| 30.03 | Vertical distance from answer to model attribution | Fixed (f24c290c) | [30.03 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/30.03-pair.png>) |

## Questions

| Finding | Detail | Result | Evidence |
|---|---|---|---|
| 28.01 | Question card footprint | Fixed (ee7cc6d0) | [28.01 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/28.01-pair.png>) |
| 28.02 | Pending question outline | Fixed (ee7cc6d0) | [28.02 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/28.02-pair.png>) |
| 28.03 | Question body fill and elevation | Fixed (d1bd926e) | [28.03 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/28.03-pair.png>) |
| 28.04 | Leading space inside a question form | Fixed (ee7cc6d0) | [28.04 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/28.04-pair.png>) |
| 28.05 | Question category glyph | Fixed (ee7cc6d0) | [28.05 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/28.05-pair.png>) |
| 28.06 | Question category chip | Fixed (f24c290c) | [28.06 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/28.06-pair.png>) |
| 28.07 | Prompt repeated twice | Fixed (ee7cc6d0) | [28.07 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/28.07-pair.png>) |
| 28.08 | Layout of the two answer choices | Fixed (ee7cc6d0) | [28.08 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/28.08-pair.png>) |
| 28.09 | Single-choice affordance | Fixed (ee7cc6d0) | [28.09 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/28.09-pair.png>) |
| 28.10 | Choice label type and emphasis | Fixed (ee7cc6d0) | [28.10 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/28.10-pair.png>) |
| 28.11 | Action alignment | Fixed (ee7cc6d0) | [28.11 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/28.11-pair.png>) |
| 28.12 | Divider above form actions | Fixed (ee7cc6d0) | [28.12 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/28.12-pair.png>) |
| 28.13 | Submit target size before selection | Fixed (ee7cc6d0) | [28.13 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/28.13-pair.png>) |
| 28.14 | Dismiss target size | Fixed (ee7cc6d0) | [28.14 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/28.14-pair.png>) |
| 28.15 | Active-turn placeholder before a pending question | Fixed (ee7cc6d0) | [28.15 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/28.15-pair.png>) |
| 49.01 | Dark-mode card and option contrast | Fixed (ee7cc6d0) | [49.01 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/49.01-pair.png>) |

## Composer and options

| Finding | Detail | Result | Evidence |
|---|---|---|---|
| 31.01 | Composer height and bottom alignment | Fixed (ee7cc6d0) | [31.01 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/31.01-pair.png>) |
| 31.02 | Writing area and inset | Fixed (d1bd926e) | [31.02 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/31.02-pair.png>) |
| 31.03 | Add button target | Fixed (ee7cc6d0) | [31.03 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/31.03-pair.png>) |
| 31.04 | Shield on approval policy chip | Fixed (d1bd926e) | [31.04 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/31.04-pair.png>) |
| 31.05 | Toolbar option spacing | Fixed (ee7cc6d0) | [31.05 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/31.05-pair.png>) |
| 31.06 | Disclosure marks on ordinary options | Fixed (ee7cc6d0) | [31.06 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/31.06-pair.png>) |
| 31.07 | Fast mode on-state treatment | Fixed (ee7cc6d0) | [31.07 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/31.07-pair.png>) |
| 31.08 | Availability of provider options during the pending turn | Fixed (ee7cc6d0) | [31.08 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/31.08-pair.png>) |
| 31.09 | Model name and thinking level | Fixed (ee7cc6d0) | [31.09 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/31.09-pair.png>) |
| 31.10 | Connection status and details | Fixed (ee7cc6d0) | [31.10 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/31.10-pair.png>) |
| 31.11 | Primary action when the draft is empty | Fixed (ee7cc6d0) | [31.11 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/31.11-pair.png>) |
| 32.01 | Keyboard focus around the writing area | Fixed (ee7cc6d0) | [32.01 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/32.01-pair.png>) |
| 33.01 | Queue action with a nonempty draft | Fixed (ee7cc6d0) | [33.01 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/33.01-pair.png>) |
| 33.02 | Position of the first typed glyph | Fixed (d1bd926e) | [33.02 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/33.02-pair.png>) |
| 34.01 | Slash list width, placement and elevation | Fixed (ee7cc6d0) | [34.01 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/34.01-pair.png>) |
| 34.02 | Command source headings | Fixed (ee7cc6d0) | [34.02 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/34.02-pair.png>) |
| 34.03 | Application command in slash suggestions | Fixed (ee7cc6d0) | [34.03 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/34.03-pair.png>) |
| 34.04 | Type used for a slash command | Fixed (ee7cc6d0) | [34.04 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/34.04-pair.png>) |
| 34.05 | Initial slash-menu keyboard selection | Fixed (ee7cc6d0) | [34.05 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/34.05-pair.png>) |
| 34.06 | Queue stays available when browsing commands | Fixed (ee7cc6d0) | [34.06 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/34.06-pair.png>) |
| 35.01 | Mention categories and their headings | Fixed (ee7cc6d0) | [35.01 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/35.01-pair.png>) |
| 35.02 | Selected mention on opening the list | Fixed (ee7cc6d0) | [35.02 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/35.02-pair.png>) |
| 35.03 | Typographic hierarchy within a file suggestion | Fixed (ee7cc6d0) | [35.03 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/35.03-pair.png>) |
| 35.04 | Hint that the file results have been capped | Fixed (ee7cc6d0) | [35.04 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/35.04-pair.png>) |
| 36.01 | Add menu and attachment picker | Fixed (ee7cc6d0) | [36.01 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/36.01-pair.png>) |
| 36.02 | Add menu · 快捷消息 | Fixed (ee7cc6d0) | [36.02 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/36.02-pair.png>) |
| 36.03 | Add menu · 斜杠命令 | Fixed (ee7cc6d0) | [36.03 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/36.03-pair.png>) |
| 36.04 | Add menu · 代码审查 | Fixed (ee7cc6d0) | [36.04 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/36.04-pair.png>) |
| 36.05 | Add menu · 实时反馈 | Fixed (ee7cc6d0) | [36.05 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/36.05-pair.png>) |
| 37.01 | Model and thinking menu while a question is pending | Fixed (ee7cc6d0) | [37.01 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/37.01-pair.png>) |

## Queued prompts

| Finding | Detail | Result | Evidence |
|---|---|---|---|
| 38.01 | Queue width relative to composer | Fixed (ee7cc6d0) | [38.01 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/38.01-pair.png>) |
| 38.02 | Queue background | Fixed (ee7cc6d0) | [38.02 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/38.02-pair.png>) |
| 38.03 | Queue count at the top of the card | Fixed (ee7cc6d0) | [38.03 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/38.03-pair.png>) |
| 38.04 | Paused queue status while a question is pending | Fixed (ee7cc6d0) | [38.04 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/38.04-pair.png>) |
| 38.05 | Resume paused queue | Fixed (ee7cc6d0) | [38.05 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/38.05-pair.png>) |
| 38.06 | Edit an already queued prompt | Fixed (ee7cc6d0) | [38.06 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/38.06-pair.png>) |
| 38.07 | Move a queued prompt up or down | Fixed (ee7cc6d0) | [38.07 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/38.07-pair.png>) |
| 38.08 | Delete action label and recognisability | Fixed (f24c290c) | [38.08 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/38.08-pair.png>) |
| 38.09 | Icon preceding a queued message | Fixed (ee7cc6d0) | [38.09 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/38.09-pair.png>) |

## Delegates

| Finding | Detail | Result | Evidence |
|---|---|---|---|
| 39.01 | delegate overview trigger | Partial (d1bd926e). The delegates trigger matches the desktop control height and style. The shared native tab strip puts its right edge at x=1428, 40 px farther right than desktop. The desktop reserves that space for the workspace-actions button tracked in 23.11. | [39.01 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/39.01-pair.png>) |
| 39.02 | delegate overview popover | Fixed (ee7cc6d0) | [39.02 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/39.02-pair.png>) |
| 39.03 | delegate overview heading | Fixed (ee7cc6d0) | [39.03 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/39.03-pair.png>) |
| 39.04 | ended-delegates fold | Fixed (ee7cc6d0) | [39.04 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/39.04-pair.png>) |
| 39.05 | unsupported session-summary section | Fixed (d1bd926e) | [39.05 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/39.05-pair.png>) |

## Dark group room

| Finding | Detail | Result | Evidence |
|---|---|---|---|
| 53.01 | Dark group composer elevation | Fixed (5a3376eb) | [53.01 comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/53.01-pair.png>) |

## Behavioral fixes

| Bug | User-visible result | Commit and verification |
|---|---|---|
| 1. Sending while continuing to type | Send detaches the submitted text, images and mention context. Its receipt leaves the next draft alone. Failed sends restore both drafts, with explicit recovery if the combined images exceed the budget. | ee7cc6d0. `failed_send_merges_the_submitted_and_newer_drafts`, `recovery_keeps_both_drafts_in_order`, source trace of both receipt branches. |
| 2. Withdrawing a queued item | The row shows 撤回中 until its receipt. A failure leaves the prompt and a Retry action. A race with dispatch or removal explains what happened. | ee7cc6d0. `failed_withdrawal_keeps_a_retryable_queue_row` and `withdrawal_races_explain_that_the_prompt_already_left_queue`. |
| 3. Older history | Loading, 加载失败 · 重试 and 已到会话开头 are visible above the list. Prepending older rows preserves the reading position, including an older page that extends the first visible turn. An unavailable runtime also exposes Retry. | ee7cc6d0, d1bd926e. `older_page_dedupes_overlap_without_reordering_the_page` and the GPUI list anchor/remeasure path. |
| 4. Late draft read | An untouched editor restores its draft. Typing and then emptying the editor leaves it empty, with 发现旧草稿 · 恢复 available. | ee7cc6d0. `initial_draft_restores_when_editor_has_not_been_edited` and `late_draft_after_user_clears_editor_offers_restore`. |
| 5. Image sizes | The picker reports filenames added or skipped and the remaining budget in raw file bytes. A PNG by itself fits up to 3,145,710 bytes under the release runtime’s 4 MiB encoded request limit. | ee7cc6d0. `raw_file_budget_matches_runtime_at_base64_padding_boundaries`. |
| 6. Chrome page comments | A screenshot and its comment enter the composer together. A full composer retains the review draft and explains the missing image. The original is consumed only after the saved comment is confirmed. | ee7cc6d0. `a_comment_requires_room_for_its_image_before_applying_text` and the draft save/revision-conflict path. |
| 7. Group quotes | Quote appends the reference and preserves the draft text, selected recipients, prior quotes and caret. Explicit handoff selects the member named by the user. | 5a3376eb, f24c290c. `quote_references_accumulate_without_duplicates` and `explicit_handoff_selects_the_named_member_even_for_an_existing_reference`. |
| 8. Group file drops | A mixed drop names both accepted and skipped files, including duplicate and outside-folder reasons. | 5a3376eb. `dropped_file_notice_names_added_and_skipped_files` and `dropped_files_stay_in_the_shared_folder`. |
| 9. Routing details | The initial machine-written group instructions fold under 投递详情. The human message stays visible, as do subsequent ordinary turns. Desktop renders the original header as user text, so this uses the exception in the brief. | ee7cc6d0. `initial_group_delivery_header_is_folded_without_hiding_the_human_message`. |

## Verification

- All 70 native crate tests passed with one test thread. [Native test log](<../../../../tt-qa-temp/parity-p1/test10.log>). The native app also built against the shared locked Cargo target with one build job. [Build log](<../../../../tt-qa-temp/parity-p1/build12.log>).
- All 14 stages passed in `npm run check:fast -- --working-tree`. [Fast-check log](<../../../../tt-qa-temp/parity-p1/fast7.log>).
- The replay checked the live Accessibility tree alongside the screenshots. It required both question choices, the queue waiting for approval, ready provider options, actual file results, the model search, the resolved approval, and visible copy and fork labels. The replay edited and withdrew a seeded queue entry through the UI and confirmed both changes in the private release database. It also opened a read call and verified that Down and Enter revealed the second user turn. [Replay](<../../../../tt-qa-temp/parity-p1/replay_final.py>) · [State checks](<../../../../tt-qa-temp/parity-p1/verify_final_states.py>) · [Queue withdrawal](<../../../../tt-qa-temp/parity-p1/native-evidence/probe-queue-withdrawn-gpui.png>) · [Tool disclosure](<../../../../tt-qa-temp/parity-p1/native-evidence/probe-read-file-disclosure-gpui.png>) · [Message navigation](<../../../../tt-qa-temp/parity-p1/native-evidence/probe-message-navigation-gpui.png>).
- The private release runtime expires pending approvals at provider connection. The visual replay temporarily pinned the one synthetic pending fixture and verified its removal afterward.
- The race and failure cases above use unit tests and handler review. Paid provider turns, live code reviews, and network-failure injection were outside the screenshot replay.
- The composer measures 760 × 95 px and clears the native client bottom by 16 px. Its screen position and the queue sit 11 px below the desktop reference because the desktop has an inset outer frame. The group input measures 894 × 34 px. Its native textarea paints its first glyph 11 px inside the control. The dark question card samples #3a3a3c, with #2a2a2c inset choices.
- The original desktop crop for 29.02 used y=0 and showed unrelated text. The comparison uses the visible answered-step value from the original desktop frame and records its DOM coordinates. [Comparison](<../../../../tt-qa-temp/parity-p1/after/by-id/29.02-pair.png>).
