# ThreadTerm browser extension for Windows
1. Use a matching ThreadTerm runtime **and** renderer from this branch. The host never launches, restarts or upgrades ThreadTerm.
2. From the repository root: `node native/chrome-extension/build.mjs`. This bundles the desktop picker and agent controller with esbuild. The checked-in bundles are ready to load.
3. Build `native/chrome-host/Cargo.toml` and run `native/chrome-host/register-host.ps1` in PowerShell. Default executable: `native/chrome-host/target/debug/threadterm-chrome-host.exe`. Optional `-Edge` / `-Chromium`. The registration is for this Windows user, only this extension origin. Undo with the matching `unregister-host.ps1`.
4. In chrome://extensions enable Developer mode → Load unpacked → choose this directory. Pin the extension. On a normal web page click the toolbar button (or Alt+Shift+U, or right-click → Comment in ThreadTerm). Choose a chat and click **Pick on this page**. Click an element, or drag a rectangle. Escape cancels. Review the actual crop, type your comment and click **Add to draft**. No message is sent. Open the target chat and review the editable text and image before sending. Providers without image input receive the screenshot file reference, as with built-in notes.
5. Chrome internal pages, Web Store and PDF viewers are excluded. For local HTML, turn on **Allow access to file URLs** in extension details. Chrome's UI language selects English or Chinese.

The manifest key is the DER/SPKI public half of an RSA-2048 keypair generated once in process with Node crypto.generateKeyPairSync; only publicKey.export({format:'der',type:'spki'}) was serialized (base64). No private key was saved. Extension ID: `gkilflihfedkcboikpjmedoicpomaega`. The native manifest pins this ID.

Host settings: per-field environment overrides THREADTERM_V3_PIPE / THREADTERM_V3_DATA, then optional host-config.json beside the executable, otherwise runtime defaults. A config must supply **both** pipeBase (without -control) and absolute dataDir. Do not leave a test config beside the owner-facing build. No credentials in manifests or Chrome storage.
Wire: one request and reply per sendNativeMessage. Commands are status, listSessions, shareTargets and addComment. A PNG crop is bounded at 640 KiB before base64, never returned to Chrome; responses are capped at 1 MiB. See [Chrome native messaging](https://developer.chrome.com/docs/extensions/develop/concepts/native-messaging) and [captureVisibleTab](https://developer.chrome.com/docs/extensions/reference/api/tabs#method-captureVisibleTab).
Runtime clients: use reviewDrafts.list({scopeProjectId:'chrome-composer',scopeRoot:sessionId}), read attachment.read({assetId:draft.shot.id}), watch state.changed(kind=reviewDrafts), then acknowledge with reviewDrafts.delete after durable insertion. No session claim for the publisher.


## Share a Chrome tab with agents

Open a loaded HTTP or HTTPS tab, open the toolbar popup and choose a saved project workspace. **Read** allows agents in that worktree to list and inspect the tab. **Control** grants the selected conversation access to the same reads plus navigation, click, type, hover, press key and select option. Use press key on a focusable ref with PageUp, PageDown, Home or End to scroll. The popup lists active shares with their destination and a **Stop sharing** button. End an existing share before changing its scope.

Chrome shows its debugger banner for the duration of the share. Navigation, closing the tab, dismissing the debugger or losing the native connection ends access. Reconnecting requires an explicit new share. Eval follows the production Electron capability setting and is unavailable in this build.

The worker opens a dedicated native port. Its host authenticates both the control and private browser connections and relays only validated browser frames. Grants live in memory. The extension's target picker receives workspace and conversation labels through a separate bounded metadata command.
