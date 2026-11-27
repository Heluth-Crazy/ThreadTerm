// Reference screenshot of a chat session in the current React UI (browser-demo mode with a fixture bridge).
// Usage: node capture-chat.mjs <url> <outDir> <theme: dark|light>
import { chromium } from 'file:///D:/project/ThreadTerm/ThreadTerm-v3/node_modules/@playwright/test/index.mjs';
import { readFileSync } from 'node:fs';
const [url = 'http://127.0.0.1:5199/', out = '.', theme = 'dark'] = process.argv.slice(2);
const fixture = readFileSync(new URL('./fixture.json', import.meta.url), 'utf8');
const browser = await chromium.launch();
const page = await browser.newPage({ viewport: { width: 1440, height: 900 }, deviceScaleFactor: 1 });
page.on('console', m => { if (['error','warning'].includes(m.type())) console.log('console:', m.type(), m.text().slice(0, 400)); }); page.on('pageerror', e => console.log('pageerror:', String(e).slice(0, 600)));
await page.addInitScript(([fixtureText, theme]) => {
  const fx = JSON.parse(fixtureText);
  const now = new Date().toISOString();
  const snapshot = () => ({ epoch: 'ref', revision: 1, projects: fx.projects.map(p => ({ ...p, createdAt: now })),
    sessions: fx.sessions.map(s => ({ ...s, createdAt: now, updatedAt: now })), settings: { revision: 0, theme, language: 'zh-CN' },
    workspaces: [], inbox: [], providers: fx.providers });
  const respond = (method, params) => {
    switch (method) {
      case 'runtime.snapshot': return snapshot();
      case 'provider.list': return snapshot().providers;
      case 'project.catalog.list': return snapshot().projects.map(p => ({ ...p, revision: 1, pinned: false, sortOrder: 0, git: { available: false } }));
      case 'plugin.list': return { directory: '', plugins: [] };
      case 'quickLaunch.list': return [];
      case 'quickLaunch.setup.read': return { revision: 0, commandIds: [] };
      case 'quickLaunch.detect': return { entries: [], truncated: false };
      case 'runtime.health': return { ok: true, mock: true };
      case 'inbox.read': return { revision: 0 };
      case 'chat.snapshot': return { items: params?.sessionId === 'chat-1' ? fx.items : [], revision: 1, hasEarlier: false };
      case 'chat.queue.read': return { items: [], revision: 0 };
      case 'chat.draft.read': return { text: '', revision: 0 };
      case 'chat.options': return { options: [], commands: [], loadState: 'ready' };
      case 'chat.feedback.read': return { notes: [] };
      case 'preview.attach': return { attachmentId: 'ref', associations: [] };
      case 'preview.detach': case 'preview.ack': return {};
      case 'chat.context.read': return null;
      case 'chat.connect': case 'chat.connection': return { sessionId: params?.sessionId, runtimeEpoch: 'ref', connectionGeneration: 1, revision: 1, phase: 'ready', optionsLoadState: 'ready' };
      case 'session.renew': return { leaseEpoch: params?.leaseEpoch ?? 1 };
      case 'catalog.visibility.list': case 'worktree.list': case 'draft.list': case 'review.list': case 'agentReview.list': case 'history.list': case 'device.list': return [];
      default: throw new Error('reference bridge: unsupported ' + method);
    }
  };
  const ok = v => () => Promise.resolve(v), off = () => () => {};
  window.threadterm = { platform: 'browser', request: async (m, p) => respond(m, p), onEvent: off, onDesktopNavigate: off,
    windowState: ok({ maximized: false }), onWindowState: off, subscribeOutput: ok(() => {}), chooseDirectory: ok(null), attachFiles: ok([]),
    openExternalFiles: ok([]), chooseSavePath: ok(null), exportFile: ok(null), activateDataRelocation: ok({ activated: false }),
    windowAction: ok(), openWindow: ok(), openExternal: ok(), openPluginsFolder: ok(), pickPageTarget: ok(null), cancelPagePick: ok(),
    markPageTarget: ok(false), inspectPageTarget: ok({ styles: {}, cssEdits: [] }), readPageShot: ok(undefined), deletePageShots: ok(),
    onPageContextMenu: off, openDirectory: ok(), desktopPreferences: ok({ shortcuts: {} }), testNotification: ok({ sent: false }),
    exportDiagnostics: ok(null), scheduleElectronCacheCleanup: ok({ scheduled: false, available: false }) };
}, [fixture, theme]);
await page.goto(url);
await page.waitForTimeout(2000);
await page.getByText('修复登录偶尔超时', { exact: false }).first().click();
await page.waitForTimeout(2500);
await page.screenshot({ path: `${out}/ref-${theme}-chat.png` });
await page.evaluate(() => { const log = document.querySelector('.v3-chat-log'); const scroller = log?.closest('[class*=scroll]') ?? log?.parentElement; for (let n = log; n; n = n.parentElement) if (n.scrollHeight > n.clientHeight + 4 && getComputedStyle(n).overflowY !== 'visible') { n.scrollTop = 0; break; } });
await page.waitForTimeout(800);
await page.screenshot({ path: `${out}/ref-${theme}-chat-top.png` });
await page.setViewportSize({ width: 1440, height: 1300 });
await page.waitForTimeout(1200);
await page.screenshot({ path: `${out}/ref-${theme}-chat-tall.png` });
await browser.close();
