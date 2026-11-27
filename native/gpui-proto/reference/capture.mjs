// Reference screenshots of the current (Electron/React) ThreadTerm window, rendered in Chromium from the Vite dev
// server's browser-demo mode. Usage: node capture.mjs <url> <outDir> [theme]
import { chromium } from 'file:///D:/project/ThreadTerm/ThreadTerm-v3/node_modules/@playwright/test/index.mjs';
const [url = 'http://127.0.0.1:5199/', out = '.', theme = 'dark'] = process.argv.slice(2);
const browser = await chromium.launch();
const page = await browser.newPage({ viewport: { width: 1440, height: 900 }, deviceScaleFactor: 1 });
page.on('console', m => { if (m.type() === 'error') console.log('console:', m.text().slice(0, 200)); });
await page.goto(url);
await page.waitForTimeout(2500);
await page.screenshot({ path: `${out}/ref-${theme}-home.png` });
console.log(await page.title());
await browser.close();
