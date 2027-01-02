// The page that shows another PC's client (ui/linkview.html), in Edge, with a picture encoded by the app
// (link/video.rs wrote it to link.bin). Run by the Check workflow on Windows.
import { createServer } from 'node:http';
import { readFileSync } from 'node:fs';
import { chromium } from 'playwright-core';

const repo = process.argv[2];
const pieces = readFileSync(`${repo}/link.bin`);
const server = createServer((req, res) => {
  if (req.url.startsWith('/link.bin')) return res.end(pieces);
  res.setHeader('content-type', 'text/html');
  res.end(readFileSync(`${repo}/ui/linkview.html`));
}).listen(8399, '127.0.0.1');
const browser = await chromium.launch({ channel: 'msedge', headless: true });
const page = await browser.newPage();
const errors = [];
page.on('pageerror', (e) => errors.push(String(e)));
page.on('console', (m) => ['error', 'warning'].includes(m.type()) && errors.push(m.text()));
await page.addInitScript(() => {
  let sent = false;
  window.calls = [];
  window.__TAURI_INTERNALS__ = {
    invoke: async (cmd, args) => {
      if (cmd === 'link_view_next') {
        if (sent) { await new Promise((r) => setTimeout(r, 200)); return new ArrayBuffer(0); }
        sent = true;
        return (await fetch('/link.bin')).arrayBuffer();
      }
      if (cmd === 'link_view_info') return { client: 'Some Pilot', peer: 'Maggie', connected: true, may_fly: true, got: 1 };
      window.calls.push([cmd, args]);
      return {};
    },
  };
});
await page.goto('http://127.0.0.1:8399/linkview.html?view=1');
await page.waitForTimeout(3500);
const seen = await page.evaluate(() => {
  const c = document.getElementById('c');
  const at = (x, y) => [...c.getContext('2d').getImageData(x, y, 1, 1).data];
  return { w: c.width, h: c.height, top: at(320, 90), bottom: at(320, 270), what: document.getElementById('what').textContent };
});
console.log(JSON.stringify(seen), errors);
// Fly it: a click, a key, and letting go.
await page.mouse.move(300, 20);
await page.click('#fly');
await page.mouse.move(400, 300);
await page.mouse.down();
await page.mouse.up();
await page.keyboard.press('F1');
await page.keyboard.press('ControlRight');
await page.keyboard.press('F2');
await page.waitForTimeout(300);
const calls = (await page.evaluate(() => window.calls)).filter(([c]) => c === 'link_hands').map(([, a]) => a);
const hands = calls.flatMap((a) => a.hands ?? []).filter((h) => h.k !== 'move').map((h) => `${h.k}:${h.code ?? h.b}:${h.down}`);
console.log(JSON.stringify(calls.map((a) => a.on)), hands.join(' '));
await browser.close();
server.close();
const near = (a, b) => Math.abs(a - b) < 45;
const ok = seen.w === 640 && seen.h === 360 && near(seen.top[0], 40) && near(seen.bottom[0], 200) && calls[0].on === true && calls.at(-1).on === false
  && hands.join(' ') === 'button:0:true button:0:false key:F1:true key:F1:false';
if (!ok) { console.error('::error::the page does not show or fly it right'); process.exit(1); }
