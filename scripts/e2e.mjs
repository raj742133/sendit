// End-to-end check of the room server: join, approval, upload, download, zip, folders, notes, and the security rules.
// End-to-end check of the Rust server (sendit-cli): join, approval, upload, download, zip, folders, notes, security rules.
// Usage: node scripts/e2e.mjs [path-to-sendit-cli.exe]
import { spawn } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import crypto from 'node:crypto';
import assert from 'node:assert/strict';

const bin = process.argv[2] || process.env.SENDIT_CLI || path.join(process.env.CARGO_TARGET_DIR || 'src-tauri/target', 'debug', 'sendit-cli.exe');
const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'sendit-e2e-'));
const port = 49000 + Math.floor(Math.random() * 500);
const child = spawn(bin, ['--config-dir', path.join(tmp, 'cfg'), '--dir', path.join(tmp, 'received'), '--port', String(port), '--no-open', '--json'], { stdio: ['ignore', 'pipe', 'inherit'] });
const info = await new Promise((resolve, reject) => {
  let buf = '';
  child.stdout.on('data', (d) => { buf += d; const i = buf.indexOf('\n'); if (i >= 0) { try { resolve(JSON.parse(buf.slice(0, i))); } catch (e) { reject(e); } } });
  child.on('exit', (c) => reject(new Error('server exited ' + c)));
});
const room = { stop: async () => child.kill() };
const origin = `http://127.0.0.1:${info.port}`;
const root = new URL(info.hostUrl).pathname;
const hk = new URL(info.hostUrl).searchParams.get('hk');
const A = (p) => `${origin}${root}api/${p}`;
let pass = 0;
const ok = (name) => { pass++; console.log('  ok  ' + name); };

// jar-less cookie handling
const cookieOf = (r) => (r.headers.get('set-cookie') || '').split(';')[0];
const J = (cookie, extra = {}) => ({ headers: { 'x-sendit': '1', 'content-type': 'application/json', cookie, ...extra } });

try {
  // wrong token and bad host header are invisible
  assert.equal((await fetch(`${origin}/r/nope/api/hello`)).status, 404); ok('wrong token -> 404');
  assert.equal((await fetch(`${origin}/`)).status, 404); ok('root -> 404');
  const rebind = await new Promise((resolve) => {
    import('node:http').then(({ default: http }) => {
      http.get({ host: '127.0.0.1', port: info.port, path: root + 'api/hello', headers: { host: 'evil.example.com' } }, (r) => resolve(r.statusCode));
    });
  });
  assert.equal(rebind, 404); ok('foreign Host header (DNS rebinding) -> 404');
  assert.equal((await fetch(`${origin}/s/../../package.json`)).status, 404); ok('static path traversal blocked');

  // host
  let r = await fetch(A('join'), { method: 'POST', ...J('', {}), body: JSON.stringify({ hk, name: 'x' }) });
  const hostCookie = cookieOf(r);
  assert.equal(r.status, 200); assert.ok(hostCookie.startsWith('sid=host.')); ok('host joins with host key');
  r = await fetch(A('join'), { method: 'POST', ...J(''), body: JSON.stringify({ hk: 'wrong', name: 'x' }) });
  assert.ok(!cookieOf(r).startsWith('sid=host.')); ok('wrong host key does not make a host');

  // guest: pending, cannot see anything, host approves
  r = await fetch(A('join'), { method: 'POST', ...J(''), body: JSON.stringify({ name: 'Guest Laptop' }) });
  const guest = cookieOf(r);
  assert.equal((await r.json()).status, 'pending'); ok('guest joins as pending');
  r = await fetch(A('upload?name=a.txt'), { method: 'PUT', headers: { 'x-sendit': '1', cookie: guest }, body: 'hello' });
  assert.equal(r.status, 403); ok('pending guest cannot upload');
  r = await fetch(A('host/links'), { headers: { cookie: guest } });
  assert.equal(r.status, 403); ok('guest cannot use host API');
  const guestId = guest.split('=')[1].split('.')[0];
  r = await fetch(A(`host/devices/${guestId}/approve`), { method: 'POST', ...J(hostCookie) });
  assert.equal(r.status, 200); ok('host approves guest');

  // CSRF-style: missing x-sendit header / foreign origin
  r = await fetch(A('text'), { method: 'POST', headers: { cookie: guest, 'content-type': 'application/json' }, body: JSON.stringify({ text: 'x' }) });
  assert.equal(r.status, 403); ok('POST without x-sendit header refused');
  r = await fetch(A('text'), { method: 'POST', ...J(guest, { origin: 'http://evil.example.com' }), body: JSON.stringify({ text: 'x' }) });
  assert.equal(r.status, 403); ok('foreign Origin refused');

  // guest -> host upload (streamed, 20 MB)
  const big = crypto.randomBytes(20 * 1024 * 1024);
  r = await fetch(A('upload?name=big.bin&batch=b1'), { method: 'PUT', headers: { 'x-sendit': '1', cookie: guest }, body: big });
  assert.equal(r.status, 201);
  const bigItem = await r.json();
  const saved = fs.readFileSync(path.join(tmp, 'received', 'big.bin'));
  assert.ok(saved.equals(big)); ok('20 MB upload lands intact in the received folder');

  // same name again -> renamed
  r = await fetch(A('upload?name=big.bin&batch=b2'), { method: 'PUT', headers: { 'x-sendit': '1', cookie: guest }, body: 'x' });
  assert.equal(r.status, 201);
  assert.ok(fs.existsSync(path.join(tmp, 'received', 'big (1).bin'))); ok('name clash becomes "big (1).bin"');

  // hostile names
  for (const [name, rel] of [['..\\..\\evil.txt', ''], ['x.txt', '../../escape/x.txt'], ['CON', ''], ['a:b?.txt', ''], ['x', 'C:\\Windows\\win.ini']]) {
    r = await fetch(A(`upload?name=${encodeURIComponent(name)}&rel=${encodeURIComponent(rel)}&batch=h`), { method: 'PUT', headers: { 'x-sendit': '1', cookie: guest }, body: 'z' });
    assert.equal(r.status, 201);
  }
  const outside = fs.readdirSync(tmp).filter((x) => x !== 'cfg' && x !== 'received');
  assert.deepEqual(outside, []); ok('path traversal names stay inside the received folder');
  const recvNames = fs.readdirSync(path.join(tmp, 'received'), { recursive: true }).map(String);
  assert.ok(!recvNames.some((n) => /[<>:"|?*]/.test(path.basename(n)))); ok('illegal Windows characters sanitised');

  // folder upload keeps structure, one unique root
  for (const rel of ['Trip/a.jpg', 'Trip/sub/b.jpg']) {
    r = await fetch(A(`upload?name=${encodeURIComponent(path.basename(rel))}&rel=${encodeURIComponent(rel)}&batch=f1`), { method: 'PUT', headers: { 'x-sendit': '1', cookie: guest }, body: rel });
    assert.equal(r.status, 201);
  }
  assert.equal(fs.readFileSync(path.join(tmp, 'received', 'Trip', 'sub', 'b.jpg'), 'utf8'), 'Trip/sub/b.jpg'); ok('folder structure preserved');

  // resumable upload: the connection drops half way, the next request carries on from what arrived
  {
    const data = crypto.randomBytes(3 * 1024 * 1024), uid = 'resume-test-' + crypto.randomBytes(4).toString('hex');
    const url = (off) => A(`upload?name=resumed.bin&batch=rs&uid=${uid}&offset=${off}&total=${data.length}`);
    const G = { 'x-sendit': '1', cookie: guest };
    r = await fetch(A(`upload-status?uid=${uid}`), { headers: G });
    assert.equal((await r.json()).have, 0); ok('a new resumable upload starts at 0');
    const half = 1200000;
    const { default: http } = await import('node:http');
    await new Promise((resolve) => {
      const u = new URL(url(0));
      const rq = http.request(u, { method: 'PUT', headers: { ...G, 'content-length': String(data.length) } }, () => resolve());
      rq.on('error', () => resolve());
      rq.write(data.subarray(0, half), () => setTimeout(() => { rq.destroy(); }, 300));
    });
    let have = 0;
    for (let i = 0; i < 20 && have < half; i++) { await new Promise((x) => setTimeout(x, 150)); have = (await (await fetch(A(`upload-status?uid=${uid}`), { headers: G })).json()).have; }
    assert.equal(have, half); ok('after the drop the server still reports the bytes that arrived');
    assert.ok(!fs.existsSync(path.join(tmp, 'received', 'resumed.bin'))); ok('nothing appears under the real name until the file is complete');
    r = await fetch(url(500), { method: 'PUT', headers: G, body: data.subarray(500) });
    assert.equal(r.status, 409); assert.equal((await r.json()).have, half); ok('a resume from the wrong offset is refused and says where to start');
    r = await fetch(url(half), { method: 'PUT', headers: G, body: data.subarray(half) });
    assert.equal(r.status, 201); ok('resuming from the reported offset finishes the upload');
    assert.ok(fs.readFileSync(path.join(tmp, 'received', 'resumed.bin')).equals(data)); ok('the resumed file is byte for byte identical');
    r = await fetch(A(`upload?name=bad.bin&uid=${uid}&offset=0&total=10`), { method: 'PUT', headers: G, body: 'abc' });
    assert.equal(r.status, 400); ok('a range that does not add up to the total is refused');
    r = await fetch(A('upload?name=bad.bin&uid=x&offset=0&total=3'), { method: 'PUT', headers: G, body: 'abc' });
    assert.equal(r.status, 400); ok('a malformed upload id is refused');
    assert.ok(!fs.readdirSync(path.join(tmp, 'received')).some((f) => f.startsWith('.sendit-resume-'))); ok('no partial files are left behind');
  }

  // host -> guest: host uploads, guest downloads with range
  r = await fetch(A('upload?name=host-file.txt&batch=h1'), { method: 'PUT', headers: { 'x-sendit': '1', cookie: hostCookie }, body: '0123456789' });
  const hostItem = await r.json();
  r = await fetch(A(`items/${hostItem.id}/file`), { headers: { cookie: guest } });
  assert.equal(await r.text(), '0123456789'); ok('guest downloads host file');
  r = await fetch(A(`items/${hostItem.id}/file`), { headers: { cookie: guest, range: 'bytes=2-5' } });
  assert.equal(r.status, 206); assert.equal(await r.text(), '2345'); ok('range request (resume) works');
  assert.equal((await fetch(A(`items/${hostItem.id}/file`))).status, 401); ok('download without session refused');

  // zip of the folder batch, verify with system unzip tool (python zipfile)
  r = await fetch(A('batches/f1/zip'), { headers: { cookie: hostCookie } });
  assert.equal(r.status, 200);
  const zipBuf = Buffer.from(await r.arrayBuffer());
  const zp = path.join(tmp, 'trip.zip');
  fs.writeFileSync(zp, zipBuf);
  const { execFileSync } = await import('node:child_process');
  const py = `import zipfile,sys;z=zipfile.ZipFile(sys.argv[1]);assert z.testzip() is None;print(sorted(z.namelist()))`;
  const listing = execFileSync('python', ['-c', py, zp]).toString().trim();
  assert.equal(listing, "['Trip/a.jpg', 'Trip/sub/b.jpg']"); ok('zip is valid and keeps folder layout');

  // text
  r = await fetch(A('text'), { method: 'POST', ...J(guest), body: JSON.stringify({ text: 'https://example.com/hello' }) });
  assert.equal(r.status, 201); ok('text note');

  // snapshot visible to guest through SSE
  const sse = await fetch(A('events'), { headers: { cookie: guest } });
  const reader = sse.body.getReader();
  let buf = '';
  while (!buf.includes('data: ') || !buf.endsWith('\n\n')) { const { value, done } = await reader.read(); if (done) break; buf += new TextDecoder().decode(value); }
  const snap = JSON.parse(buf.split('data: ')[1]);
  reader.cancel();
  assert.equal(snap.me.status, 'approved');
  assert.ok(snap.items.length >= 6 && !snap.items.some((i) => 'path' in i)); ok('SSE snapshot has items and never leaks server paths');
  assert.ok(!snap.devices.some((d) => d.secretHash)); ok('snapshot never leaks secrets');

  // remove: guest can remove own, not host's
  r = await fetch(A(`items/${hostItem.id}`), { method: 'DELETE', ...J(guest) });
  assert.equal(r.status, 403); ok("guest cannot remove host's item");
  r = await fetch(A(`items/${bigItem.id}`), { method: 'DELETE', ...J(guest) });
  assert.equal(r.status, 200); ok('guest removes own item');

  // revoke: removed device loses access immediately
  r = await fetch(A(`host/devices/${guestId}/remove`), { method: 'POST', ...J(hostCookie) });
  r = await fetch(A('text'), { method: 'POST', ...J(guest), body: JSON.stringify({ text: 'x' }) });
  assert.equal(r.status, 401); ok('removed device is locked out');

  // rotate: old link dies
  r = await fetch(A('host/rotate'), { method: 'POST', ...J(hostCookie) });
  assert.equal(r.status, 200);
  assert.equal((await fetch(A('hello'))).status, 404); ok('new link invalidates the old one');

  console.log(`\n${pass} checks passed`);
} catch (e) {
  console.error('\nFAILED:', e);
  process.exitCode = 1;
} finally {
  await room.stop();
  fs.rmSync(tmp, { recursive: true, force: true });
  process.exit(process.exitCode || 0);
}
