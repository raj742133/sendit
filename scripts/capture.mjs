// Regenerates the README media (docs/img/*) from the real UI: starts a throwaway room, fills it with demo
// devices and files, drives headless Edge/Chrome over CDP and writes PNG screenshots plus raw GIF frames.
// Then `python scripts/make_gifs.py` assembles the GIFs.
// Usage: node scripts/capture.mjs [path-to-sendit-cli.exe]
import { spawn } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import crypto from 'node:crypto';

const bin = process.argv[2] || process.env.SENDIT_CLI || path.join(process.env.CARGO_TARGET_DIR || 'src-tauri/target', 'release', 'sendit-cli.exe');
const browsers = ['C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe', 'C:/Program Files/Google/Chrome/Application/chrome.exe'];
const browser = browsers.find((p) => fs.existsSync(p));
if (!browser) throw new Error('Edge or Chrome not found');

const out = path.resolve('docs/img');
const frames = path.resolve('docs/.frames');
fs.rmSync(frames, { recursive: true, force: true });
fs.mkdirSync(out, { recursive: true });
fs.mkdirSync(frames, { recursive: true });

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'sendit-shots-'));
const port = 47950;
const server = spawn(bin, ['--config-dir', path.join(tmp, 'cfg'), '--dir', path.join(tmp, 'received'), '--port', String(port), '--no-open', '--json'], { stdio: ['ignore', 'pipe', 'inherit'] });
const info = await new Promise((resolve, reject) => {
  let buf = '';
  server.stdout.on('data', (d) => { buf += d; const i = buf.indexOf('\n'); if (i >= 0) resolve(JSON.parse(buf.slice(0, i))); });
  server.on('exit', (c) => reject(new Error('server exited ' + c)));
});
const origin = `http://127.0.0.1:${info.port}`;
const root = new URL(info.hostUrl).pathname;
const hk = new URL(info.hostUrl).searchParams.get('hk');
const A = (p) => `${origin}${root}api/${p}`;
const cookieOf = (r) => (r.headers.get('set-cookie') || '').split(';')[0];
const J = (cookie) => ({ headers: { 'x-sendit': '1', 'content-type': 'application/json', cookie } });

// ---- demo room ----
const hostCookie = cookieOf(await fetch(A('join'), { method: 'POST', ...J(''), body: JSON.stringify({ hk, name: 'x' }) }));
const guest = async (name) => {
  const r = await fetch(A('join'), { method: 'POST', ...J(''), body: JSON.stringify({ name }) });
  const c = cookieOf(r);
  return { cookie: c, id: c.split('=')[1].split('.')[0] };
};
const maya = await guest("Maya's laptop");
await fetch(A(`host/devices/${maya.id}/approve`), { method: 'POST', ...J(hostCookie) });
const put = (who, name, bytes, batch, rel) =>
  fetch(A(`upload?name=${encodeURIComponent(name)}&batch=${batch}${rel ? '&rel=' + encodeURIComponent(rel) : ''}`), { method: 'PUT', headers: { 'x-sendit': '1', cookie: who }, body: crypto.randomBytes(bytes) });
const say = (who, text) => fetch(A('text'), { method: 'POST', ...J(who), body: JSON.stringify({ text }) });

// host -> guest (the SEND sheet in the host view)
await put(hostCookie, 'Trip-itinerary.pdf', 482_000, 'h1');
await put(hostCookie, 'Wedding-playlist.m3u', 6_400, 'h2');
await say(hostCookie, 'Wifi at the flat: sunny-day-42 (case sensitive)');
// guest -> host (the ARRIVALS sheet)
await put(maya.cookie, 'Q3-budget.xlsx', 1_850_000, 'g1');
await put(maya.cookie, 'IMG_4021.jpg', 3_900_000, 'g2');
await put(maya.cookie, 'IMG_4022.jpg', 4_100_000, 'g2b');
await put(maya.cookie, 'draft-v3.docx', 212_000, 'g3');
await say(maya.cookie, 'Slides are in the folder, the speaker notes are in the doc. Back at 6.');
for (const [n, s] of [['notes.md', 3_100], ['logo.svg', 12_000], ['demo.mp4', 18_400_000]]) await put(maya.cookie, `project-files/${n}`, s, 'g4', `project-files/${n}`);

// ---- CDP ----
const dbg = 9333;
const profile = fs.mkdtempSync(path.join(os.tmpdir(), 'sendit-cdp-'));
const chrome = spawn(browser, [`--remote-debugging-port=${dbg}`, `--user-data-dir=${profile}`, '--headless=new', '--no-first-run', '--disable-gpu', '--hide-scrollbars', 'about:blank'], { stdio: 'ignore' });
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
let targets;
for (let i = 0; i < 50; i++) { try { targets = await (await fetch(`http://127.0.0.1:${dbg}/json`)).json(); break; } catch { await sleep(200); } }
const page = targets.find((t) => t.type === 'page');
const ws = new WebSocket(page.webSocketDebuggerUrl);
await new Promise((r) => (ws.onopen = r));
let id = 0; const pending = new Map();
ws.onmessage = (m) => { const d = JSON.parse(m.data); if (d.id && pending.has(d.id)) { pending.get(d.id)(d); pending.delete(d.id); } };
const cdp = (method, params = {}) => new Promise((res, rej) => { const n = ++id; pending.set(n, (d) => (d.error ? rej(new Error(d.error.message)) : res(d.result))); ws.send(JSON.stringify({ id: n, method, params })); });
const ev = async (expr) => (await cdp('Runtime.evaluate', { expression: expr, awaitPromise: true, returnByValue: true })).result.value;
const shot = async (file, clip) => fs.writeFileSync(file, Buffer.from((await cdp('Page.captureScreenshot', { format: 'png', ...(clip ? { captureBeyondViewport: true, clip: { ...clip, scale: 1 } } : {}) })).data, 'base64'));
const view = (w, h, mobile = false) => cdp('Emulation.setDeviceMetricsOverride', { width: w, height: h, deviceScaleFactor: mobile ? 2 : 1.5, mobile });
const go = async (url) => { await cdp('Page.navigate', { url }); await sleep(1200); };
const tidy = () => ev(`(() => { for (const e of document.querySelectorAll('.dev .nm, .dev span')) if (e.textContent.trim().toLowerCase() === ${JSON.stringify(os.hostname().toLowerCase())}) e.textContent = 'Studio-PC'; const g = document.getElementById('gb-host'); if (g) g.textContent = 'Studio-PC'; for (const id of ['join-title', 'join-host', 'wait-host']) { const e = document.getElementById(id); if (e) e.textContent = e.textContent.replace(new RegExp(${JSON.stringify(os.hostname())}, 'ig'), 'Studio-PC'); } for (const e of document.querySelectorAll('.peer__name, .slip__txt b, .peer__msg')) e.textContent = e.textContent.replace(new RegExp(${JSON.stringify(os.hostname())}, 'ig'), "Dana's MacBook"); for (const e of document.querySelectorAll('.peer__sub')) e.textContent = '192.168.1.24 \u00b7 encrypted'; for (const e of document.querySelectorAll('#w-peer option, .hist__txt span, #nb-trusted')) e.textContent = e.textContent.replace(new RegExp(${JSON.stringify(os.hostname())}, 'ig'), "Dana's MacBook"); const f = document.getElementById('folder-path'); if (f) f.textContent = 'C:/Users/you/Downloads/SendIt'; return 1; })()`);
const setTheme = async (t, m = 'light') => { await ev(`localStorage.setItem('sendit-theme','${t}'); localStorage.setItem('sendit-mode','${m}')`); await go(info.hostUrl); await ev(`document.fonts.ready.then(()=>1)`); await sleep(500); await tidy(); };

await cdp('Page.enable'); await cdp('Runtime.enable');
await go(`${origin}/`); // origin for localStorage (404 page is fine)
await view(1280, 860);

// 1) theme gallery (desktop)
const themes = [['waybill', 'light'], ['waybill', 'dark'], ['plain', 'light'], ['plain', 'dark']];
for (const [t, m] of themes) { await setTheme(t, m); await sleep(600); await shot(path.join(out, `theme-${t}-${m}.png`)); fs.copyFileSync(path.join(out, `theme-${t}-${m}.png`), path.join(frames, `themes-${themes.findIndex((x) => x[0] === t && x[1] === m)}.png`)); }

// 2) hero: waybill with the QR closed, plus the drag-over state
await setTheme('waybill');
await ev(`!document.querySelector('#qrpanel').hidden && document.getElementById('lb-qr').click(); 1`); await sleep(400);
await shot(path.join(out, 'hero.png'));
await ev(`document.getElementById('drop').classList.add('is-over'); 1`); await sleep(400);
const box = await ev(`(() => { const r = document.getElementById('drop').getBoundingClientRect(); return {x: r.x - 16, y: r.y - 16, width: r.width + 32, height: r.height + 32}; })()`);
await shot(path.join(out, 'dragover.png'), box);
await ev(`document.getElementById('drop').classList.remove('is-over'); 1`);

// 3) mobile: host view and the guest's join page (fresh, no cookie => asks to join)
await view(390, 844, true);
await setTheme('waybill'); await sleep(300); await shot(path.join(out, 'mobile-host.png'));
await setTheme('plain', 'dark'); await sleep(300); await shot(path.join(out, 'mobile-plain-dark.png'));
await ev(`localStorage.setItem('sendit-theme','waybill'); localStorage.setItem('sendit-mode','light'); 1`);
await cdp('Network.enable'); await cdp('Network.clearBrowserCookies');
await go(`${origin}${root}`); await sleep(500); await tidy();
await shot(path.join(out, 'mobile-join.png'));

// 4) join request slip (host sees a second device knocking)
await view(1280, 860);
const studio = await guest("Dana's MacBook");
await go(info.hostUrl); await ev(`document.fonts.ready.then(()=>1)`); await sleep(600); await tidy();
const slip = await ev(`(() => { const r = document.getElementById('requests').getBoundingClientRect(); return {x: Math.max(0,r.x - 20), y: Math.max(0, r.y - 150), width: Math.min(1280, r.width + 40), height: r.height + 150 + 40}; })()`);
await shot(path.join(out, 'join-request.png'), slip);
await fetch(A(`host/devices/${studio.id}/deny`), { method: 'POST', ...J(hostCookie) });

// 4b) nearby devices: a second SendIt on this machine shows up, then sends an offer
const server2 = spawn(bin, ['--config-dir', path.join(tmp, 'cfg2'), '--dir', path.join(tmp, 'received2'), '--port', String(port + 1), '--no-open', '--json'], { stdio: ['ignore', 'pipe', 'inherit'] });
const info2 = await new Promise((resolve) => { let buf = ''; server2.stdout.on('data', (d) => { buf += d; const i = buf.indexOf(String.fromCharCode(10)); if (i >= 0) resolve(JSON.parse(buf.slice(0, i))); }); });
const root2 = new URL(info2.hostUrl).pathname;
const A2 = (p) => `http://127.0.0.1:${info2.port}${root2}api/${p}`;
const host2 = cookieOf(await fetch(A2('join'), { method: 'POST', ...J(''), body: JSON.stringify({ hk: new URL(info2.hostUrl).searchParams.get('hk'), name: 'x' }) }));
await setTheme('waybill', 'light');
await sleep(4000);
const peerId = await (async () => { for (let i = 0; i < 30; i++) { const ac = new AbortController(); const r = await fetch(A2('events'), { headers: { cookie: host2 }, signal: ac.signal }); const t = new TextDecoder().decode((await r.body.getReader().read()).value); ac.abort(); const p = JSON.parse(t.match(/data: (.*)$/m)[1]).nearby.peers[0]; if (p) return p.id; await sleep(500); } })();
if (peerId) {
  // one finished transfer, so the history panel has something to show
  fetch(A2(`host/peers/${peerId}/send-text`), { method: 'POST', ...J(host2), body: JSON.stringify({ text: 'Door code for the flat is 4417' }) }).catch(() => {});
  for (let i = 0; i < 30; i++) {
    const ac = new AbortController();
    const r = await fetch(A('events'), { headers: { cookie: hostCookie }, signal: ac.signal });
    const t = new TextDecoder().decode((await r.body.getReader().read()).value); ac.abort();
    const o = JSON.parse(t.match(/data: (.*)$/m)[1]).nearby.offers[0];
    if (o) { await fetch(A(`host/offers/${o.id}/accept`), { method: 'POST', ...J(hostCookie) }); break; }
    await sleep(500);
  }
  await sleep(1500);
  await ev(`document.getElementById('history').open = true; 1`);
  await sleep(1500);
  fetch(A2(`host/peers/${peerId}/offer`), { method: 'POST', ...J(host2), body: JSON.stringify({ label: 'Trip photos', files: [{ id: '1', name: 'Trip/IMG_2041.jpg', size: 4200000 }, { id: '2', name: 'Trip/IMG_2042.jpg', size: 3900000 }, { id: '3', name: 'notes.txt', size: 900 }] }) }).catch(() => {});
  await ev(`window.scrollTo(0, 0); 1`); await sleep(1500);
  await tidy();
  for (const [t, m] of [['waybill', 'light'], ['plain', 'dark']]) {
    await setTheme(t, m); await sleep(1400); await ev(`document.getElementById('history').open = true; 1`); await sleep(1800); await tidy();
    const nb = await ev(`(() => { const a = document.getElementById('offers').getBoundingClientRect(), b = document.getElementById('history').getBoundingClientRect(); return {x: 0, y: Math.max(0, a.y - 20), width: 1280, height: b.bottom - a.y + 40}; })()`);
    await shot(path.join(out, `nearby-${t}-${m}.png`), nb);
  }
}
server2.kill();

// 5) live transfer frames: a second guest sends files while we record the host view
await view(1100, 760);
await setTheme('waybill');
await ev(`document.querySelector('#qrpanel').hidden || document.getElementById('lb-qr').click(); 1`);
await ev(`document.getElementById('tab-in') && 1`);
await sleep(400);
const live = await guest("Sam's tablet");
await fetch(A(`host/devices/${live.id}/approve`), { method: 'POST', ...J(hostCookie) });
await sleep(800);
let n = 0;
const grab = async (count, gap) => { for (let i = 0; i < count; i++) { await tidy(); fs.writeFileSync(path.join(frames, `live-${String(n++).padStart(3, '0')}.png`), Buffer.from((await cdp('Page.captureScreenshot', { format: 'png' })).data, 'base64')); await sleep(gap); } };
await grab(4, 150);
await ev(`document.getElementById('drop').classList.add('is-over'); 1`); await grab(5, 150);
await ev(`document.getElementById('drop').classList.remove('is-over'); 1`);
const sends = (async () => { await put(live.cookie, 'Boarding-pass.pdf', 310_000, 'l1'); await sleep(700); await put(live.cookie, 'beach-0612.jpg', 4_800_000, 'l2'); await sleep(900); await say(live.cookie, 'Landed. See you at arrivals.'); })();
await grab(16, 110);
await sends; await grab(10, 120);
await grab(8, 200);

ws.close(); chrome.kill(); server.kill(); server2.kill();
await sleep(800); try { fs.rmSync(profile, { recursive: true, force: true }); } catch {}
console.log('done', fs.readdirSync(out));
