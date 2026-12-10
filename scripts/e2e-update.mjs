// Update check against a fake GitHub: a newer release shows up as "available" in the host's snapshot,
// an older one does not, and the headless server refuses to install (only the desktop app can).
// Needs a debug build of sendit-cli (the API address override exists only there).
// Usage: node scripts/e2e-update.mjs [path-to-sendit-cli.exe]
import { spawn } from 'node:child_process';
import http from 'node:http';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import assert from 'node:assert/strict';

const bin = process.argv[2] || process.env.SENDIT_CLI || path.join(process.env.CARGO_TARGET_DIR || 'src-tauri/target', 'debug', 'sendit-cli.exe');
const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'sendit-upd-'));
let pass = 0;
const ok = (n) => { pass++; console.log('  ok  ' + n); };
let tag = 'v99.0.0';
const gh = http.createServer((req, res) => {
  res.setHeader('content-type', 'application/json');
  res.end(JSON.stringify({ tag_name: tag, html_url: 'https://github.com/raj742133/sendit/releases/tag/' + tag, body: 'Fixes things.\n- one\n- two', assets: [
    { name: 'SendIt.exe', size: 5000000, browser_download_url: 'https://github.com/raj742133/sendit/releases/download/' + tag + '/SendIt.exe' },
    { name: 'SendIt.exe.sha256', size: 90, browser_download_url: 'https://github.com/raj742133/sendit/releases/download/' + tag + '/SendIt.exe.sha256' },
    { name: 'SendIt.dmg', size: 9000000, browser_download_url: 'https://evil.example.com/SendIt.dmg' }] }));
}).listen(0, '127.0.0.1');
await new Promise((r) => gh.once('listening', r));
const apiUrl = `http://127.0.0.1:${gh.address().port}/`;

const child = spawn(bin, ['--config-dir', path.join(tmp, 'cfg'), '--dir', path.join(tmp, 'recv'), '--port', '47981', '--no-open', '--json'], { stdio: ['ignore', 'pipe', 'inherit'], env: { ...process.env, SENDIT_UPDATE_API: apiUrl } });
try {
  const info = await new Promise((resolve, reject) => { let b = ''; child.stdout.on('data', (d) => { b += d; const i = b.indexOf('\n'); if (i >= 0) resolve(JSON.parse(b.slice(0, i))); }); child.on('exit', (c) => reject(new Error('exited ' + c))); });
  const root = new URL(info.hostUrl).pathname, hk = new URL(info.hostUrl).searchParams.get('hk');
  const A = (p) => `http://127.0.0.1:${info.port}${root}api/${p}`;
  const j = await fetch(A('join'), { method: 'POST', headers: { 'x-sendit': '1', 'content-type': 'application/json' }, body: JSON.stringify({ hk, name: 'h' }) });
  const cookie = j.headers.get('set-cookie').split(';')[0];
  const H = { 'x-sendit': '1', 'content-type': 'application/json', cookie };
  const snap = async () => { const ac = new AbortController(); const r = await fetch(A('events'), { headers: { cookie }, signal: ac.signal }); const t = new TextDecoder().decode((await r.body.getReader().read()).value); ac.abort(); return JSON.parse(t.match(/data: (.*)$/m)[1]); };

  let r = await fetch(A('host/update/check'), { method: 'POST', headers: H });
  let u = await r.json();
  assert.equal(u.state, 'available'); assert.equal(u.latest, '99.0.0'); assert.match(u.current, /^\d+\.\d+\.\d+$/); ok('a newer release is reported as available');
  assert.ok(u.page.startsWith('https://github.com/raj742133/sendit/releases')); ok('the release page link stays on this repo');
  assert.equal(u.canInstall, false); ok('the headless server does not offer to install');
  assert.equal((await snap()).update.state, 'available'); ok('the host snapshot carries the update state');
  r = await fetch(A('host/update/install'), { method: 'POST', headers: H });
  assert.equal(r.status, 409); assert.equal((await r.json()).error, 'cannot-install'); ok('install is refused outside the desktop app');

  assert.equal(u.skipped, false);
  r = await fetch(A('host/update/skip'), { method: 'POST', headers: H });
  assert.equal(r.status, 200);
  assert.equal((await snap()).update.skipped, true); ok('skipping a version marks it skipped in the snapshot');
  assert.equal(JSON.parse(fs.readFileSync(path.join(tmp, 'cfg', 'config.json'), 'utf8')).skipVersion, '99.0.0'); ok('the skipped version is saved, so it stays skipped after a restart');
  u = await (await fetch(A('host/update/check'), { method: 'POST', headers: H })).json();
  assert.equal(u.skipped, false); ok('checking by hand brings a skipped version back');

  tag = 'v0.0.1';
  u = await (await fetch(A('host/update/check'), { method: 'POST', headers: H })).json();
  assert.equal(u.state, 'none'); ok('an older release is ignored');
  r = await fetch(A('host/update/skip'), { method: 'POST', headers: H });
  assert.equal(r.status, 409); ok('there is nothing to skip when no update is available');

  r = await fetch(A('host/open-url'), { method: 'POST', headers: H, body: JSON.stringify({ url: 'https://github.com/raj742133/sendit/releases/tag/v1.2.0' }) });
  assert.equal(r.status, 200); ok('release pages can be opened');
  r = await fetch(A('host/open-url'), { method: 'POST', headers: H, body: JSON.stringify({ url: 'https://github.com/raj742133/sendit/releases/../../evil' }) });
  assert.equal(r.status, 400); ok('lookalike or odd URLs are refused');
  r = await fetch(A('host/open-url'), { method: 'POST', headers: H, body: JSON.stringify({ url: 'https://github.com/raj742133evil/x' }) });
  assert.equal(r.status, 400); ok('other github accounts are refused');
  console.log(`\n${pass} checks passed`);
} catch (e) { console.error('\nFAILED:', e.message); process.exitCode = 1; }
finally { child.kill(); gh.close(); await new Promise((r) => setTimeout(r, 300)); try { fs.rmSync(tmp, { recursive: true, force: true }); } catch {} }
