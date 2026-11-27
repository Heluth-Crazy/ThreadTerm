import { chromium } from 'file:///D:/project/ThreadTerm/ThreadTerm-v3/node_modules/@playwright/test/index.mjs';
import { readFileSync, writeFileSync } from 'node:fs';
const src = readFileSync(new URL('./capture-chat.mjs', import.meta.url), 'utf8');
const initBody = src.slice(src.indexOf('await page.addInitScript('), src.indexOf('await page.goto(url);'));
const browser = await chromium.launch();
for (const theme of ['dark', 'light']) {
  const page = await browser.newPage({ viewport: { width: 1440, height: 1300 }, deviceScaleFactor: 1 });
  const url = 'http://127.0.0.1:5199/', fixture = readFileSync(new URL('./fixture.json', import.meta.url), 'utf8');
  await eval(`(async () => { ${initBody} })()`);
  await page.goto(url); await page.waitForTimeout(1500);
  await page.getByText('修复登录偶尔超时').first().click(); await page.waitForTimeout(2000);
  const result = await page.evaluate(() => {
    const pick = (el) => { if (!el) return null; const s = getComputedStyle(el), r = el.getBoundingClientRect(); return { cls: String(el.className).slice(0, 60), rect: [Math.round(r.x), Math.round(r.y), Math.round(r.width), Math.round(r.height)], color: s.color, bg: s.backgroundColor, border: `${s.borderTopWidth} ${s.borderTopColor}`, radius: s.borderTopLeftRadius, font: `${s.fontWeight} ${s.fontSize}/${s.lineHeight} ${s.fontFamily.split(',')[0]}`, pad: s.padding, shadow: s.boxShadow === 'none' ? undefined : s.boxShadow }; };
    const q = (sel) => pick(document.querySelector(sel));
    const vars = {}; const rs = getComputedStyle(document.documentElement);
    for (const sheet of document.styleSheets) { try { for (const rule of sheet.cssRules) { if (rule.style) for (const name of rule.style) if (name.startsWith('--')) vars[name] = rs.getPropertyValue(name).trim(); } } catch {} }
    const composerText = document.querySelector('textarea, [contenteditable=true]');
    let composerBox = composerText; for (let i = 0; composerBox && i < 6; i++) { composerBox = composerBox.parentElement; if (getComputedStyle(composerBox).borderTopWidth !== '0px') break; }
    return { vars, pre: q('.v3-chat-log pre'), inlineCode: q('.v3-chat-log p code'), th: q('.v3-chat-log th'), td: q('.v3-chat-log td'), table: q('.v3-chat-log table'),
      composerText: pick(composerText), composerBox: pick(composerBox), header: q('.app-shell header') ?? q('header'), tabbar: pick(document.querySelector('.workspace-tab')?.parentElement), tabActive: q('.workspace-tab.active'),
      main: pick(document.querySelector('.v3-chat-log')?.closest('main')), fold: q('details.chat-fold summary') ?? q('details summary'), userBubble: q('article.v3-chat-message.user'),
      sessIcon: q('.sess-row.active img, .sess-row.active svg'), sendBtn: pick([...document.querySelectorAll('button')].filter(b => b.getBoundingClientRect().y > 1200).pop()) };
  });
  writeFileSync(new URL(`./tokens-${theme}.json`, import.meta.url), JSON.stringify(result, null, 1));
  await page.close();
}
await browser.close();
