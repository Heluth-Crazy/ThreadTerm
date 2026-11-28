# P4 impact

This worktree has no .codegraph directory. Inspected source and callers with rg. Shell construction, sync, first route, page navigation and tab-strip rendering control the Workbench, session tools, modal visibility and keyboard focus. Preserve explicit session launch, machine actions, fixture launch and creation routes. Only the tab-strip plus opens the scoped session switcher. The independent new-session action still creates sessions. Store::apply and reload feed sidebar, pages and bell. Preserve read receipts separately from the state of a decision. NewSession::create completion can outlive its form. Compare the form entity at delivery. Settings palette resolution already runs on sync for the unforced theme. Confirm using a launch without --light or --dark.

| Changed area | Callers and affected flow | Regression coverage |
| --- | --- | --- |
| Landing, picker and creation | Shell startup, tab strip, sidebar brand, project and machine creation | Explicit chat launch, Home, keyboard dismissal, branch handoff and delayed completion |
| Inbox rows and Store refresh | Runtime snapshot, chat approval projection, delegation acceptance and resolution events | Pending after read, receipts scoped to one item, stable positions through incoming events and stale snapshots |
| Rules supervision | Store refresh, rule editor, activity sample and Inbox rendering | Defaults, thresholds, successive stalls, activity and read-failure reset |
| All Terminals and badge | Shell sidebar, scoped worktree visibility, catalogue controls, session history | 23 default cards, 40 in All Sessions, four-column layout, read-only inspection, selection and output search |
| Settings | Shared switch control, shortcuts, agent context menu and colour resolver | Switch cadence, dialog inset, provider controls and all eight exact saved-theme swatches |

The investigation of asynchronous creation reached level 3. A write-lock stimulus in the pilot prevented the write itself. The successful reproduction instead delayed only the isolated runtime while the form was dismissed, then checked the UI, session, branch, saved draft, transcript and process records. The Inbox probe used the same level of cross-layer verification for read state and arrival ordering.
