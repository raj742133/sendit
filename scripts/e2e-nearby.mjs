// End-to-end check of nearby devices (LocalSend v2 protocol): two SendIt servers on this machine find each
// other over UDP multicast, one sends files to the other, and the receiver's accept/decline and the
// protocol's safety rules hold. Needs a network adapter with an IPv4 address (Wi-Fi or Ethernet).
// Usage: node scripts/e2e-nearby.mjs [path-to-sendit-cli.exe]
import { spawn, spawnSync } from 'node:child_process';
import fs from 'node:fs';
import http from 'node:http';
import https from 'node:https';
import os from 'node:os';
import path from 'node:path';
import assert from 'node:assert/strict';
import crypto from 'node:crypto';

const bin = process.argv[2] || process.env.SENDIT_CLI || path.join(process.env.CARGO_TARGET_DIR || 'src-tauri/target', 'debug', 'sendit-cli.exe');
const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'sendit-nearby-'));
let pass = 0;
const ok = (n) => { pass++; console.log('  ok  ' + n); };
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

async function start(name, port) {
  const child = spawn(bin, ['--config-dir', path.join(tmp, name, 'cfg'), '--dir', path.join(tmp, name, 'recv'), '--port', String(port), '--name', `test-${name}`, '--no-open', '--json'], { stdio: ['ignore', 'pipe', 'inherit'], env: { ...process.env, SENDIT_TEST_DROP: '300000', SENDIT_TEST_SLOW: '150' } });
  const info = await new Promise((resolve, reject) => {
    let buf = '';
    child.stdout.on('data', (d) => { buf += d; const i = buf.indexOf('\n'); if (i >= 0) resolve(JSON.parse(buf.slice(0, i))); });
    child.on('exit', (c) => reject(new Error(`${name} exited ${c}`)));
  });
  const origin = `http://127.0.0.1:${info.port}`;
  const root = new URL(info.hostUrl).pathname;
  const hk = new URL(info.hostUrl).searchParams.get('hk');
  const api = (p) => `${origin}${root}api/${p}`;
  const r = await fetch(api('join'), { method: 'POST', headers: { 'x-sendit': '1', 'content-type': 'application/json' }, body: JSON.stringify({ hk, name: 'host' }) });
  const cookie = (r.headers.get('set-cookie') || '').split(';')[0];
  const H = (extra = {}) => ({ 'x-sendit': '1', 'content-type': 'application/json', cookie, ...extra });
  const snap = async () => {
    const ac = new AbortController();
    const res = await fetch(api('events'), { headers: { cookie }, signal: ac.signal });
    const reader = res.body.getReader();
    let buf = '';
    for (;;) {
      const { value, done } = await reader.read();
      if (done) break;
      buf += new TextDecoder().decode(value);
      const m = buf.match(/data: (.*)\n/);
      if (m) { ac.abort(); return JSON.parse(m[1]); }
    }
  };
  return { name, child, port: info.port, origin, api, H, snap, recv: path.join(tmp, name, 'recv') };
}
async function until(fn, what, ms = 25000) {
  const t = Date.now();
  for (;;) { const v = await fn(); if (v) return v; if (Date.now() - t > ms) throw new Error('timed out: ' + what + ' | A sends: ' + JSON.stringify((await A.snap()).nearby.sends.map((x) => [x.state, x.label])) + ' | B offers: ' + (await B.snap()).nearby.offers.length); await sleep(300); }
}

const A = await start('a', 47961);
const B = await start('b', 47962);
let C;
try {
  // discovery
  const peerOfA = await until(async () => (await A.snap()).nearby.peers.find((p) => p.name === 'test-b'), 'A discovers B');
  ok('A discovers B over multicast');
  const peerOfB = await until(async () => (await B.snap()).nearby.peers.find((p) => p.name === 'test-a'), 'B discovers A');
  ok('B discovers A');
  assert.ok(/^[0-9a-f]{16}$/.test(peerOfA.id) && peerOfA.ip); ok('peers carry an opaque id and an address');

  assert.equal(peerOfA.secure, true); ok('the peer announced HTTPS, so sends to it are encrypted and pinned');
  // A sends one file to B; B accepts
  const offer = fetch(A.api(`host/peers/${peerOfA.id}/offer`), { method: 'POST', headers: A.H(), body: JSON.stringify({ label: 'hello.txt', files: [{ id: 'f1', name: 'hello.txt', size: 5 }] }) });
  const pending = await until(async () => (await B.snap()).nearby.offers[0], 'offer reaches B');
  assert.equal(pending.count, 1); assert.deepEqual(pending.names, ['hello.txt']); ok('B sees a pending offer with the file name');
  assert.equal((await A.snap()).nearby.sends[0].state, 'waiting'); ok('A shows "waiting" until B decides');
  let r = await fetch(B.api(`host/offers/${pending.id}/accept`), { method: 'POST', headers: B.H() });
  assert.equal(r.status, 200);
  const sent = await (await offer).json();
  assert.ok(sent.sendId); ok('B accepts, A gets a send id');
  r = await fetch(A.api(`host/peers/${peerOfA.id}/upload/${sent.sendId}/f1`), { method: 'PUT', headers: { 'x-sendit': '1', cookie: A.H().cookie, 'content-length': '5' }, body: 'hello' });
  assert.equal(r.status, 200);
  assert.equal(fs.readFileSync(path.join(B.recv, 'hello.txt'), 'utf8'), 'hello'); ok('file lands in B\'s received folder');
  const sb = await B.snap();
  assert.ok(sb.items.some((i) => i.name === 'hello.txt' && i.fromName)); ok('it shows up in B\'s Arrivals');
  assert.equal((await A.snap()).nearby.sends[0].state, 'done'); ok('A marks the send as done');
  assert.equal((await A.snap()).nearby.sends[0].secure, true); ok('the finished send went over HTTPS');

  // decline
  const o2 = fetch(A.api(`host/peers/${peerOfA.id}/offer`), { method: 'POST', headers: A.H(), body: JSON.stringify({ files: [{ id: 'f1', name: 'no.txt', size: 1 }] }) });
  const p2 = await until(async () => (await B.snap()).nearby.offers[0], 'second offer');
  await fetch(B.api(`host/offers/${p2.id}/decline`), { method: 'POST', headers: B.H() });
  const d = await o2;
  assert.equal(d.status, 403); assert.equal((await d.json()).error, 'declined'); ok('declined offers are refused');
  assert.ok(!fs.existsSync(path.join(B.recv, 'no.txt'))); ok('nothing is written after a decline');

  // approved devices (a phone on the private link) sending through this PC, only when the host allows it
  const ja = await fetch(A.api('join'), { method: 'POST', headers: { 'x-sendit': '1', 'content-type': 'application/json' }, body: JSON.stringify({ name: 'Phone' }) });
  const pc = (ja.headers.get('set-cookie') || '').split(';')[0];
  await fetch(A.api(`host/devices/${pc.split('=')[1].split('.')[0]}/approve`), { method: 'POST', headers: A.H() });
  const PH = { 'x-sendit': '1', 'content-type': 'application/json', cookie: pc };
  const phoneSnap = async () => {
    const ac = new AbortController();
    const res = await fetch(A.api('events'), { headers: { cookie: pc }, signal: ac.signal });
    const t = new TextDecoder().decode((await res.body.getReader().read()).value); ac.abort();
    return JSON.parse(t.match(/data: (.*)\n/)[1]);
  };
  assert.ok(!('nearby' in (await phoneSnap()))); ok('by default an approved phone sees no nearby devices');
  r = await fetch(A.api(`nearby/peers/${peerOfA.id}/send-text`), { method: 'POST', headers: PH, body: JSON.stringify({ text: 'hi' }) });
  assert.equal(r.status, 403); ok('and cannot send through the host');
  r = await fetch(A.api('host/share-nearby'), { method: 'POST', headers: PH, body: JSON.stringify({ on: true }) });
  assert.equal(r.status, 403); ok('a phone cannot switch sharing on for itself');
  await fetch(A.api('host/share-nearby'), { method: 'POST', headers: A.H(), body: JSON.stringify({ on: true }) });
  const ps = (await phoneSnap()).nearby;
  assert.ok(ps && ps.guest && ps.peers.some((p) => p.name === 'test-b')); ok('once the host allows it, the phone sees the nearby devices');
  assert.ok(ps.peers.every((p) => !('ip' in p) && !('fingerprint' in p))); ok('without their network addresses');
  r = await fetch(A.api(`nearby/peers/${peerOfA.id}/send-text`), { method: 'POST', headers: PH, body: JSON.stringify({ text: 'from the phone' }) });
  assert.equal(r.status, 200);
  const po = await until(async () => (await B.snap()).nearby.offers[0], 'offer from phone');
  assert.equal(po.from, 'Phone via test-a'); ok('the receiver is told which phone it came from');
  await fetch(B.api(`host/offers/${po.id}/accept`), { method: 'POST', headers: B.H() });
  await until(async () => (await B.snap()).items.find((i) => i.kind === 'text' && JSON.stringify(i).includes('from the phone')), 'phone note arrives'); ok('the text from the phone arrives as a note');
  r = await fetch(A.api(`nearby/peers/${peerOfA.id}/send-paths`), { method: 'POST', headers: PH, body: JSON.stringify({ paths: [path.join(tmp, 'pin-me.txt')] }) });
  assert.equal(r.status, 404); ok('a phone cannot make the host send files from its disk');
  r = await fetch(A.api(`host/peers/${peerOfA.id}/send-text`), { method: 'POST', headers: PH, body: JSON.stringify({ text: 'x' }) });
  assert.equal(r.status, 403); ok('the host-only routes stay closed to phones');
  const hostOffer = fetch(A.api(`host/peers/${peerOfA.id}/offer`), { method: 'POST', headers: A.H(), body: JSON.stringify({ label: 'h.txt', files: [{ id: 'f1', name: 'h.txt', size: 1 }] }) });
  const hostSend = await until(async () => (await A.snap()).nearby.sends.find((x) => x.state === 'waiting'), 'host send waiting');
  assert.ok(!(await phoneSnap()).nearby.sends.some((x) => x.id === hostSend.id)); ok('a phone does not see the hosts own sends');
  r = await fetch(A.api(`nearby/sends/${hostSend.id}/cancel`), { method: 'POST', headers: PH });
  assert.equal(r.status, 404); ok('a phone cannot cancel the hosts send');
  await fetch(A.api(`host/sends/${hostSend.id}/cancel`), { method: 'POST', headers: A.H() }); await hostOffer;
  await fetch(A.api('host/share-nearby'), { method: 'POST', headers: A.H(), body: JSON.stringify({ on: false }) });
  assert.ok(!('nearby' in (await phoneSnap()))); ok('switching sharing off hides the list again');

  // cancel while the other side is still deciding
  const o3 = fetch(A.api(`host/peers/${peerOfA.id}/offer`), { method: 'POST', headers: A.H(), body: JSON.stringify({ label: 'c.txt', files: [{ id: 'f1', name: 'c.txt', size: 1 }] }) });
  await until(async () => (await B.snap()).nearby.offers[0], 'offer to cancel');
  const waitingSend = await until(async () => (await A.snap()).nearby.sends.find((x) => x.state === 'waiting'), 'A shows waiting');
  r = await fetch(A.api(`host/sends/${waitingSend.id}/cancel`), { method: 'POST', headers: A.H() });
  assert.equal(r.status, 200);
  const c3 = await o3;
  assert.equal(c3.status, 410); assert.equal((await c3.json()).error, 'cancelled'); ok('cancelling a waiting send ends the request');
  await until(async () => !(await B.snap()).nearby.offers.length, 'offer withdrawn on B'); ok('the offer disappears from B');
  assert.equal((await A.snap()).nearby.sends.find((x) => x.id === waitingSend.id).state, 'cancelled'); ok('A marks it cancelled');
  r = await fetch(A.api(`host/sends/${waitingSend.id}/cancel`), { method: 'POST', headers: A.H() });
  assert.equal(r.status, 404); ok('cancelling twice is refused');
  r = await fetch(A.api('host/sends/nope/cancel'), { method: 'POST', headers: A.H() });
  assert.equal(r.status, 404); ok('cancelling an unknown send is refused');

  // cancel in the middle of an upload
  const o4 = fetch(A.api(`host/peers/${peerOfA.id}/offer`), { method: 'POST', headers: A.H(), body: JSON.stringify({ label: 'big.bin', files: [{ id: 'f1', name: 'big.bin', size: 1000000 }] }) });
  const p4 = await until(async () => (await B.snap()).nearby.offers[0], 'offer for big file');
  await fetch(B.api(`host/offers/${p4.id}/accept`), { method: 'POST', headers: B.H() });
  const s4 = await (await o4).json();
  const up = await new Promise((resolve) => {
    const rq = http.request(A.api(`host/peers/${peerOfA.id}/upload/${s4.sendId}/f1`), { method: 'PUT', headers: { 'x-sendit': '1', cookie: A.H().cookie, 'content-length': '1000000' } }, (res) => { res.resume(); res.on('end', () => resolve(res.statusCode)); });
    rq.on('error', () => resolve('aborted'));
    rq.write(Buffer.alloc(300000));
    setTimeout(async () => {
      const mid = (await A.snap()).nearby.sends.find((x) => x.id === s4.sendId);
      assert.equal(mid.state, 'sending'); assert.ok(mid.sent > 0 && mid.sent < mid.total); ok('a running send reports bytes sent so far');
      const cr = await fetch(A.api(`host/sends/${s4.sendId}/cancel`), { method: 'POST', headers: A.H() });
      assert.equal(cr.status, 200);
      setTimeout(() => rq.destroy(), 1500);
    }, 800);
  });
  assert.notEqual(up, 200); ok('the upload stops when cancelled');
  assert.equal((await A.snap()).nearby.sends.find((x) => x.id === s4.sendId).state, 'cancelled'); ok('state stays cancelled, not failed');
  assert.ok(!fs.existsSync(path.join(B.recv, 'big.bin'))); ok('no partial file is left under the real name on B');

  // text message to a nearby device
  r = await fetch(A.api(`host/peers/${peerOfA.id}/send-text`), { method: 'POST', headers: A.H(), body: JSON.stringify({ text: '   ' }) });
  assert.equal(r.status, 400); ok('an empty text is refused');
  r = await fetch(A.api(`host/peers/${peerOfA.id}/send-text`), { method: 'POST', headers: A.H(), body: JSON.stringify({ text: 'hello note\nsecond line' }) });
  assert.equal(r.status, 200);
  const pt = await until(async () => (await B.snap()).nearby.offers[0], 'text offer');
  assert.ok(pt.names[0].includes('hello note')); ok('the receiver sees the message itself in the offer');
  await fetch(B.api(`host/offers/${pt.id}/accept`), { method: 'POST', headers: B.H() });
  const noteItem = await until(async () => (await B.snap()).items.find((i) => i.kind === 'text' && JSON.stringify(i).includes('second line')), 'note arrives');
  assert.ok(noteItem.fromName); ok('an accepted message lands in Arrivals as a note with its sender');
  assert.ok(!fs.existsSync(path.join(B.recv, 'message.txt'))); ok('no file is written for a message');

  // offers are limited to 8 a minute per sender address, and the run so far used most of them
  await sleep(66000);
  // PIN on the receiving device
  r = await fetch(B.api('host/pin'), { method: 'POST', headers: B.H(), body: JSON.stringify({ pin: 'bad pin!' }) });
  assert.equal(r.status, 400); ok('a PIN must be letters and digits only');
  r = await fetch(B.api('host/pin'), { method: 'POST', headers: B.H(), body: JSON.stringify({ pin: '4821' }) });
  assert.equal(r.status, 200); assert.equal((await B.snap()).nearby.pin, '4821'); ok('the host can set a PIN');
  const offerBody = (extra = {}) => JSON.stringify({ label: 'p.txt', files: [{ id: 'f1', name: 'p.txt', size: 1 }], ...extra });
  r = await fetch(A.api(`host/peers/${peerOfA.id}/offer`), { method: 'POST', headers: A.H(), body: offerBody() });
  assert.equal(r.status, 401); assert.equal((await r.json()).error, 'pin-required'); ok('an offer without the PIN is refused with "pin required"');
  assert.equal((await B.snap()).nearby.offers.length, 0); ok('nothing reaches the receivers screen without the PIN');
  r = await fetch(A.api(`host/peers/${peerOfA.id}/offer`), { method: 'POST', headers: A.H(), body: offerBody({ pin: '0000' }) });
  assert.equal(r.status, 401); ok('a wrong PIN is refused');
  assert.equal((await A.snap()).nearby.sends[0].state, 'pin'); ok('the sender shows that it needs a PIN');
  const o5 = fetch(A.api(`host/peers/${peerOfA.id}/offer`), { method: 'POST', headers: A.H(), body: offerBody({ pin: '4821' }) });
  const p5 = await until(async () => (await B.snap()).nearby.offers[0], 'offer with right pin');
  await fetch(B.api(`host/offers/${p5.id}/decline`), { method: 'POST', headers: B.H() });
  assert.equal((await o5).status, 403); ok('the right PIN gets through to the receiver, who still decides');

  // send from a path on A's disk: waits for the PIN, then goes on once it is typed
  const pf = path.join(tmp, 'pin-me.txt'); fs.writeFileSync(pf, 'secret');
  r = await fetch(A.api(`host/peers/${peerOfA.id}/send-paths`), { method: 'POST', headers: A.H(), body: JSON.stringify({ paths: [pf] }) });
  assert.equal(r.status, 200);
  const waiting = await until(async () => (await A.snap()).nearby.sends.find((x) => x.state === 'pin'), 'send waits for PIN');
  r = await fetch(A.api(`host/sends/${waiting.id}/pin`), { method: 'POST', headers: A.H(), body: JSON.stringify({ pin: '9999' }) });
  assert.equal(r.status, 200);
  const waiting2 = await until(async () => (await A.snap()).nearby.sends.find((x) => x.state === 'pin' && x.id !== waiting.id), 'still waiting after a wrong PIN');
  ok('a wrong PIN keeps the files waiting');
  r = await fetch(A.api(`host/sends/${waiting2.id}/pin`), { method: 'POST', headers: A.H(), body: JSON.stringify({ pin: '4821' }) });
  assert.equal(r.status, 200);
  const p6 = await until(async () => (await B.snap()).nearby.offers[0], 'offer after PIN');
  await fetch(B.api(`host/offers/${p6.id}/accept`), { method: 'POST', headers: B.H() });
  await until(() => fs.existsSync(path.join(B.recv, 'pin-me.txt')), 'file arrives');
  assert.equal(fs.readFileSync(path.join(B.recv, 'pin-me.txt'), 'utf8'), 'secret'); ok('after the right PIN the waiting files are sent');

  // guessing is slowed down (5 wrong tries a minute per address)
  const lsBase = `${B.origin}/api/localsend/v2`;
  const lsInfo = { alias: 'guesser', version: '2.0', deviceType: 'mobile', fingerprint: 'guess-fp', port: 1, protocol: 'http' };
  let last;
  for (let i = 0; i < 6; i++) last = await fetch(`${lsBase}/prepare-upload?pin=${1000 + i}`, { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ info: lsInfo, files: { a: { id: 'a', fileName: 'x', size: 1 } } }) });
  assert.equal(last.status, 429); ok('repeated wrong PINs are rate limited');
  r = await fetch(B.api('host/pin'), { method: 'POST', headers: B.H(), body: JSON.stringify({ pin: '' }) });
  assert.equal(r.status, 200); assert.equal((await B.snap()).nearby.pin, ''); ok('the PIN can be turned off');

  // folder + native-protocol client (what a LocalSend app does), raw
  const base = `${B.origin}/api/localsend/v2`;
  const info = { alias: 'LocalSend phone', version: '2.0', deviceModel: 'Pixel', deviceType: 'mobile', fingerprint: 'testfp-1234', port: 53317, protocol: 'http', download: false };
  const prep = fetch(`${base}/prepare-upload`, { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ info, files: { a1: { id: 'a1', fileName: 'Trip/day1/a.txt', size: 3, fileType: 'text/plain' }, a2: { id: 'a2', fileName: '../../evil.txt', size: 2, fileType: 'text/plain' } } }) });
  const p3 = await until(async () => (await B.snap()).nearby.offers[0], 'raw offer');
  assert.equal(p3.from, 'LocalSend phone'); assert.equal(p3.count, 2); ok('a LocalSend-style client\'s offer is shown to the host');
  const upEarly = await fetch(`${base}/upload?sessionId=${p3.id}&fileId=a1&token=x`, { method: 'POST', body: 'abc' });
  assert.equal(upEarly.status, 403); ok('uploads are refused before the host accepts');
  await fetch(B.api(`host/offers/${p3.id}/accept`), { method: 'POST', headers: B.H() });
  const grant = await (await prep).json();
  assert.ok(grant.sessionId && grant.files.a1 && grant.files.a2); ok('accepted offer returns session id and per-file tokens');
  r = await fetch(`${base}/upload?sessionId=${grant.sessionId}&fileId=a1&token=wrong`, { method: 'POST', body: 'abc' });
  assert.equal(r.status, 403); ok('wrong token is refused');
  r = await fetch(`${base}/upload?sessionId=${grant.sessionId}&fileId=a1&token=${grant.files.a1}`, { method: 'POST', body: 'abc' });
  assert.equal(r.status, 200);
  assert.equal(fs.readFileSync(path.join(B.recv, 'Trip', 'day1', 'a.txt'), 'utf8'), 'abc'); ok('folder structure from fileName is recreated');
  r = await fetch(`${base}/upload?sessionId=${grant.sessionId}&fileId=a1&token=${grant.files.a1}`, { method: 'POST', body: 'abc' });
  assert.equal(r.status, 403); ok('a token works once');
  r = await fetch(`${base}/upload?sessionId=${grant.sessionId}&fileId=a2&token=${grant.files.a2}`, { method: 'POST', body: 'zz' });
  assert.equal(r.status, 200);
  assert.ok(fs.existsSync(path.join(B.recv, 'evil.txt')) && !fs.existsSync(path.join(tmp, 'b', 'evil.txt')) && !fs.existsSync(path.join(tmp, 'evil.txt'))); ok('path traversal in fileName stays inside the received folder');
  r = await fetch(`${base}/upload?sessionId=${grant.sessionId}&fileId=a2&token=${grant.files.a2}`, { method: 'POST', body: 'zz' });
  assert.equal(r.status, 403); ok('a finished session is closed');

  // browser-origin requests and info
  r = await fetch(`${base}/prepare-upload`, { method: 'POST', headers: { 'content-type': 'text/plain', origin: 'http://evil.example.com' }, body: JSON.stringify({ info, files: { z: { id: 'z', fileName: 'x', size: 1 } } }) });
  assert.equal(r.status, 403); ok('requests with an Origin header (web pages) are refused');
  r = await fetch(`${base}/info`);
  const me = await r.json();
  assert.ok(me.alias && me.fingerprint && me.version === '2.0'); ok('GET info answers like a LocalSend device');

  // guests do not see files from nearby devices
  const jr = await fetch(B.api('join'), { method: 'POST', headers: { 'x-sendit': '1', 'content-type': 'application/json' }, body: JSON.stringify({ name: 'Guest' }) });
  const gc = (jr.headers.get('set-cookie') || '').split(';')[0];
  const gid = gc.split('=')[1].split('.')[0];
  await fetch(B.api(`host/devices/${gid}/approve`), { method: 'POST', headers: B.H() });
  const ac = new AbortController();
  const ge = await fetch(B.api('events'), { headers: { cookie: gc }, signal: ac.signal });
  const gs = JSON.parse(new TextDecoder().decode((await ge.body.getReader().read()).value).match(/data: (.*)\n/)[1]); ac.abort();
  assert.ok(gs.items.every((i) => !String(i.from).startsWith('peer:')) && !('nearby' in gs)); ok('guests never see nearby files or the nearby panel');

  // clipboard, history and the auto-send folder (each sends an offer, so wait out the rate limit first)
  await sleep(62000);
  await fetch(B.api('host/pin'), { method: 'POST', headers: B.H(), body: JSON.stringify({ pin: '' }) });
  const setClip = (t) => spawnSync('powershell', ['-NoProfile', '-Command', `Set-Clipboard -Value '${t}'`]);
  setClip('copied on A 4711');
  r = await fetch(A.api(`host/peers/${peerOfA.id}/send-clipboard`), { method: 'POST', headers: A.H() });
  assert.equal(r.status, 200);
  const cl = await until(async () => (await B.snap()).nearby.offers[0], 'clipboard offer');
  await fetch(B.api(`host/offers/${cl.id}/accept`), { method: 'POST', headers: B.H() });
  await until(async () => (await B.snap()).items.find((i) => i.kind === 'text' && JSON.stringify(i).includes('copied on A 4711')), 'clipboard text arrives'); ok('one click sends the clipboard as a note');
  r = await fetch(A.api('host/peers/0000000000000000/send-clipboard'), { method: 'POST', headers: A.H() });
  assert.equal(r.status, 404); ok('and an unknown device is refused');

  let hist = (await (await fetch(A.api('host/history'), { headers: A.H() })).json()).entries;
  assert.ok(hist.some((e) => e.dir === 'sent' && e.kind === 'text' && e.name.includes('copied on A 4711'))); ok('the sender keeps a history of what it sent');
  assert.ok(hist.some((e) => e.dir === 'sent' && e.name === 'pin-me.txt' && e.here)); ok('with the file still findable');
  const bh = (await (await fetch(B.api('host/history'), { headers: B.H() })).json()).entries;
  assert.ok(bh.some((e) => e.dir === 'received' && e.name === 'pin-me.txt' && e.peer === 'test-a')); ok('the receiver keeps its own history with the senders name');
  assert.equal((await (await fetch(A.api('host/history?q=zzznomatch'), { headers: A.H() })).json()).entries.length, 0); ok('history can be searched');
  assert.ok((await (await fetch(A.api('host/history?q=PIN-ME'), { headers: A.H() })).json()).entries.length >= 1); ok('case does not matter in the search');
  r = await fetch(A.api('host/history'), { headers: { 'x-sendit': '1', cookie: pc } });
  assert.ok(r.status === 403 || r.status === 404); ok('phones cannot read the history');
  // everything received is listed, including what approved phones upload
  r = await fetch(A.api('upload?name=from-phone.txt&batch=hp1'), { method: 'PUT', headers: { 'x-sendit': '1', cookie: pc }, body: 'phone file' });
  assert.ok(r.status === 200 || r.status === 201);
  r = await fetch(A.api('upload?name=tool.exe&batch=hp2'), { method: 'PUT', headers: { 'x-sendit': '1', cookie: pc }, body: 'MZ' });
  assert.ok(r.status === 200 || r.status === 201);
  const recv = await (await fetch(A.api('host/history?dir=received&since=0'), { headers: A.H() })).json();
  const pf1 = recv.entries.find((e) => e.name === 'from-phone.txt');
  assert.ok(pf1 && pf1.dir === 'received' && pf1.size === 10 && pf1.here); ok('a file from an approved phone shows up under Received');
  assert.ok(recv.entries.every((e) => e.dir === 'received') && recv.fresh >= 2); ok('the Received list holds only received things and counts the new ones');
  const sentOnly = await (await fetch(A.api('host/history?dir=sent'), { headers: A.H() })).json();
  assert.ok(sentOnly.entries.length && sentOnly.entries.every((e) => e.dir === 'sent') && sentOnly.received >= 2); ok('the Sent list holds only sent things');
  assert.equal((await (await fetch(A.api('host/history?dir=received&since=' + (Date.now() + 60000)), { headers: A.H() })).json()).fresh, 0); ok('nothing counts as new after the list was last seen');
  const exe = recv.entries.find((e) => e.name === 'tool.exe');
  r = await fetch(A.api(`host/history/${exe.id}/open`), { method: 'POST', headers: A.H() });
  assert.equal(r.status, 403); ok('a received program is never started from the history');
  r = await fetch(A.api('host/history/nosuchid/open'), { method: 'POST', headers: A.H() });
  assert.equal(r.status, 404); ok('opening something that is not in the history is refused');
  r = await fetch(A.api(`host/history/${pf1.id}/open`), { method: 'POST', headers: { 'x-sendit': '1', cookie: pc } });
  assert.ok(r.status === 403 || r.status === 404); ok('phones cannot open files on this PC');

  // notification settings
  let nf = (await A.snap()).notify;
  assert.deepEqual([nf.joins, nf.offers, nf.received, nf.quietPresenting, nf.muteUntil], ['toast', 'toast', 'toast', true, 0]); ok('notifications start on, as a notification, not muted');
  r = await fetch(A.api('host/notify'), { method: 'POST', headers: A.H(), body: JSON.stringify({ offers: 'loud' }) });
  assert.equal(r.status, 400); ok('an unknown level is refused');
  r = await fetch(A.api('host/notify'), { method: 'POST', headers: A.H(), body: JSON.stringify({ offers: 'sound', received: 'off' }) });
  nf = (await A.snap()).notify;
  assert.deepEqual([nf.joins, nf.offers, nf.received], ['toast', 'sound', 'off']); ok('each kind of event has its own level');
  r = await fetch(A.api('host/notify/test'), { method: 'POST', headers: A.H() });
  assert.equal((await r.json()).shown, false); ok('a test shows nothing for a level that is off');
  await fetch(A.api('host/notify'), { method: 'POST', headers: A.H(), body: JSON.stringify({ received: 'sound', quietPresenting: false }) });
  assert.deepEqual(await (await fetch(A.api('host/notify/test'), { method: 'POST', headers: A.H() })).json(), { shown: true, sound: true }); ok('a test reports a notification and a sound when both are chosen');
  await fetch(A.api('host/notify'), { method: 'POST', headers: A.H(), body: JSON.stringify({ muteMinutes: 60 }) });
  nf = (await A.snap()).notify;
  assert.equal(nf.muted, true); assert.ok(nf.muteUntil > Date.now() + 59 * 60000 && nf.muteUntil < Date.now() + 61 * 60000); ok('muting for an hour sets a time an hour away');
  assert.equal((await (await fetch(A.api('host/notify/test'), { method: 'POST', headers: A.H() })).json()).shown, false); ok('nothing is shown while muted');
  await fetch(A.api('host/notify'), { method: 'POST', headers: A.H(), body: JSON.stringify({ muteMinutes: -1 }) });
  nf = (await A.snap()).notify; assert.ok(nf.muted && nf.muteUntil > 4e12); ok('"until I turn it on" has no end time');
  await fetch(A.api('host/notify'), { method: 'POST', headers: A.H(), body: JSON.stringify({ muteMinutes: 0 }) });
  nf = (await A.snap()).notify; assert.equal(nf.muted, false); assert.equal(nf.muteUntil, 0); ok('unmuting works');
  r = await fetch(A.api('host/notify'), { method: 'POST', headers: { 'x-sendit': '1', 'content-type': 'application/json', cookie: pc }, body: JSON.stringify({ muteMinutes: -1 }) });
  assert.ok(r.status === 403 || r.status === 404); ok('phones cannot change the notification settings');
  assert.equal((await A.snap()).notify.muted, false);
  assert.ok(!('notify' in (await (async () => { const ac = new AbortController(); const rs = await fetch(A.api('events'), { headers: { cookie: pc }, signal: ac.signal }); const rd = rs.body.getReader(); let b = ''; for (;;) { const { value } = await rd.read(); b += new TextDecoder().decode(value); const mm = b.match(/data: (.*)\n/); if (mm) { ac.abort(); return JSON.parse(mm[1]); } } })()))); ok('and they never see them');
  await fetch(A.api('host/notify'), { method: 'POST', headers: A.H(), body: JSON.stringify({ offers: 'toast', received: 'toast', quietPresenting: true }) });

  const pm = hist.find((e) => e.name === 'pin-me.txt');
  r = await fetch(A.api(`host/history/${pm.id}/resend`), { method: 'POST', headers: A.H(), body: JSON.stringify({ peer: peerOfA.id }) });
  assert.equal(r.status, 200);
  const rs = await until(async () => (await B.snap()).nearby.offers[0], 'resend offer');
  assert.ok(JSON.stringify(rs).includes('pin-me.txt')); ok('a past file can be sent again');
  await fetch(B.api(`host/offers/${rs.id}/decline`), { method: 'POST', headers: B.H() });

  const W = path.join(tmp, 'watched'); fs.mkdirSync(W); fs.writeFileSync(path.join(W, 'old.txt'), 'old');
  r = await fetch(A.api('host/watch'), { method: 'POST', headers: A.H(), body: JSON.stringify({ dir: A.recv, peer: peerOfA.id }) });
  assert.equal(r.status, 400); ok('the folder you receive into cannot be watched');
  r = await fetch(A.api('host/watch'), { method: 'POST', headers: A.H(), body: JSON.stringify({ dir: W, peer: peerOfA.id }) });
  assert.equal(r.status, 200); assert.equal((await A.snap()).nearby.watch.name, 'test-b'); ok('a folder can be watched');
  await sleep(4000);
  fs.writeFileSync(path.join(W, 'fresh.txt'), 'fresh file');
  fs.writeFileSync(path.join(W, 'half.part'), 'x');
  const wo = await until(async () => (await B.snap()).nearby.offers[0], 'auto-send offer', 40000);
  assert.deepEqual(wo.names, ['fresh.txt']); ok('a new file is offered on its own, old files and part files are not');
  await fetch(B.api(`host/offers/${wo.id}/accept`), { method: 'POST', headers: B.H() });
  await until(() => fs.existsSync(path.join(B.recv, 'fresh.txt')), 'auto-sent file arrives');
  assert.equal(fs.readFileSync(path.join(B.recv, 'fresh.txt'), 'utf8'), 'fresh file'); ok('and arrives intact');
  await fetch(A.api('host/watch'), { method: 'POST', headers: A.H(), body: JSON.stringify({ off: true }) });
  assert.equal((await A.snap()).nearby.watch, null); ok('auto-send can be stopped');
  await fetch(A.api('host/history'), { method: 'DELETE', headers: A.H() });
  assert.equal((await (await fetch(A.api('host/history'), { headers: A.H() })).json()).entries.length, 0); ok('history can be cleared');

  // trusted devices: B trusts A, so A's files arrive without a prompt (and without the PIN)
  const sa = await A.snap(), sbn = await B.snap();
  const bAsSeenByA = sa.nearby.peers.find((p) => p.name === 'test-b');
  assert.ok(/^[0-9A-F]{4}-[0-9A-F]{4}$/.test(sbn.nearby.code) && bAsSeenByA.code === sbn.nearby.code && !bAsSeenByA.trusted); ok('each SendIt shows a short code, and the other one sees the same code');
  const aAsSeenByB = sbn.nearby.peers.find((p) => p.name === 'test-a');
  r = await fetch(B.api(`host/peers/${aAsSeenByB.id}/trust`), { method: 'POST', headers: B.H(), body: JSON.stringify({ on: true }) });
  assert.equal(r.status, 200); assert.equal((await B.snap()).nearby.trusted[0].code, sa.nearby.code); ok('B can trust A');
  const tf = path.join(tmp, 'trusted.txt'); fs.writeFileSync(tf, 'no prompt please');
  await fetch(B.api('host/pin'), { method: 'POST', headers: B.H(), body: JSON.stringify({ pin: '7777' }) });
  r = await fetch(A.api(`host/peers/${peerOfA.id}/send-paths`), { method: 'POST', headers: A.H(), body: JSON.stringify({ paths: [tf] }) });
  assert.equal(r.status, 200);
  await until(() => fs.existsSync(path.join(B.recv, 'trusted.txt')), 'trusted file arrives', 20000);
  assert.equal(fs.readFileSync(path.join(B.recv, 'trusted.txt'), 'utf8'), 'no prompt please'); ok('a trusted device sends with no prompt and no PIN');
  assert.equal((await B.snap()).nearby.offers.length, 0); ok('nothing was left waiting for approval');
  // someone who only copied the headers cannot pose as A
  const lsInfoB = await (await fetch(`${B.origin}/api/localsend/v2/info`)).json();
  const forged = await new Promise((resolve) => {
    const rq = https.request({ host: '127.0.0.1', port: lsInfoB.port, path: '/api/localsend/v2/prepare-upload', method: 'POST', rejectUnauthorized: false, headers: { 'content-type': 'application/json', 'x-sendit-auth': `v1.${'A'.repeat(43)}.${Date.now()}.${'B'.repeat(86)}` } }, (res) => { res.resume(); resolve(res.statusCode); });
    rq.end(JSON.stringify({ info: { alias: 'evil', fingerprint: 'x' }, files: { a: { id: 'a', fileName: 'a', size: 1 } } }));
  });
  assert.equal(forged, 401); ok('a forged signature is treated as a stranger (PIN needed)');
  r = await fetch(B.api(`host/peers/${aAsSeenByB.id}/trust`), { method: 'POST', headers: B.H(), body: JSON.stringify({ on: false }) });
  assert.equal((await B.snap()).nearby.trusted.length, 0); ok('trust can be withdrawn');
  fs.writeFileSync(tf, 'again');
  r = await fetch(A.api(`host/peers/${peerOfA.id}/send-paths`), { method: 'POST', headers: A.H(), body: JSON.stringify({ paths: [tf] }) });
  await until(async () => (await A.snap()).nearby.sends.find((x) => x.state === 'pin'), 'untrusted send needs the PIN again'); ok('after that the PIN is needed again');
  await fetch(B.api('host/pin'), { method: 'POST', headers: B.H(), body: JSON.stringify({ pin: '' }) });

  // resume: SendIt to SendIt carries on after a dropped connection (the debug build drops A's first attempt after 300 KB)
  const big = crypto.randomBytes(2_000_000); const bf = path.join(tmp, 'big-resume.bin'); fs.writeFileSync(bf, big);
  r = await fetch(A.api(`host/peers/${peerOfA.id}/send-paths`), { method: 'POST', headers: A.H(), body: JSON.stringify({ paths: [bf] }) });
  assert.equal(r.status, 200);
  const bo = await until(async () => (await B.snap()).nearby.offers.find((o) => JSON.stringify(o).includes('big-resume.bin')), 'big offer');
  await fetch(B.api(`host/offers/${bo.id}/accept`), { method: 'POST', headers: B.H() });
  await until(() => fs.existsSync(path.join(B.recv, 'big-resume.bin')), 'big file arrives after the drop', 60000);
  assert.ok(fs.readFileSync(path.join(B.recv, 'big-resume.bin')).equals(big)); ok('a send that broke half way carries on and arrives byte for byte');
  const bs = (await A.snap()).nearby.sends.find((x) => x.label.includes('big-resume'));
  assert.equal(bs.state, 'done'); assert.equal(bs.sent, bs.total); ok('and the sender shows it as done, with the right byte count');
  assert.ok(!fs.readdirSync(B.recv).some((n) => n.startsWith('.sendit-resume-'))); ok('no leftover partial files');

  // the receiving side of the same protocol, driven by hand
  const raw = crypto.randomBytes(200_000);
  const lsb = `${B.origin}/api/localsend/v2`;
  const rawPrep = fetch(`${lsb}/prepare-upload`, { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ info: { alias: 'rawsender', version: '2.0', deviceType: 'desktop', fingerprint: 'raw-fp-1', port: 1, protocol: 'http' }, files: { a: { id: 'a', fileName: 'raw.bin', size: raw.length, fileType: 'application/octet-stream' } } }) });
  const ro = await until(async () => (await B.snap()).nearby.offers.find((o) => o.from === 'rawsender'), 'raw offer');
  await fetch(B.api(`host/offers/${ro.id}/accept`), { method: 'POST', headers: B.H() });
  const rp = await (await rawPrep).json();
  const qs = (extra = '') => `sessionId=${rp.sessionId}&fileId=a&token=${rp.files.a}${extra}`;
  await new Promise((resolve) => {
    const rq = http.request(`${lsb}/upload?${qs('&offset=0')}`, { method: 'POST', headers: { 'content-length': raw.length } });
    rq.on('error', () => {}); rq.write(raw.subarray(0, 50_000));
    setTimeout(() => { rq.destroy(); resolve(); }, 300);
  });
  let st;
  for (let i = 0; i < 20; i++) { st = await (await fetch(`${lsb}/upload-status?${qs()}`)).json(); if (!st.busy) break; await sleep(300); }
  assert.ok(st.have > 0 && st.have <= 50_000 && !st.busy); ok('the receiver reports how much of a broken upload it kept');
  r = await fetch(`${lsb}/upload-status?sessionId=${rp.sessionId}&fileId=a&token=wrong`);
  assert.equal(r.status, 403); ok('and only to the holder of the token');
  r = await fetch(`${lsb}/upload?${qs('&offset=' + (st.have + 7))}`, { method: 'POST', body: raw.subarray(st.have + 7) });
  assert.equal(r.status, 409); ok('a wrong starting point is refused');
  r = await fetch(`${lsb}/upload?${qs('&offset=' + st.have)}`, { method: 'POST', body: raw.subarray(st.have) });
  assert.equal(r.status, 200);
  assert.ok(fs.readFileSync(path.join(B.recv, 'raw.bin')).equals(raw)); ok('sending the rest completes the file intact');

  // the same files to several devices at once
  C = await start('c', 47963);
  const peerC = await until(async () => (await A.snap()).nearby.peers.find((p) => p.name === 'test-c'), 'A discovers C');
  r = await fetch(A.api('host/send-many'), { method: 'POST', headers: A.H(), body: JSON.stringify({ peers: ['0000000000000000'], paths: [tf] }) });
  assert.equal(r.status, 404); ok('sending to a device that is not there is refused');
  const bothFile = path.join(tmp, 'for-both.txt'); fs.writeFileSync(bothFile, 'hello to both');
  r = await fetch(A.api('host/send-many'), { method: 'POST', headers: A.H(), body: JSON.stringify({ peers: [peerOfA.id, peerC.id, peerC.id, 'nonsense'], paths: [bothFile] }) });
  assert.equal(r.status, 200);
  const multi = await r.json();
  assert.equal(multi.devices, 2); assert.equal(multi.count, 1); ok('one request offers the files to each device once (duplicates and unknown ids dropped)');
  for (const X of [B, C]) {
    const ofr = await until(async () => (await X.snap()).nearby.offers.find((o) => o.names.includes('for-both.txt')), `offer reaches ${X.name}`);
    await fetch(X.api(`host/offers/${ofr.id}/accept`), { method: 'POST', headers: X.H() });
  }
  await until(() => fs.existsSync(path.join(B.recv, 'for-both.txt')) && fs.existsSync(path.join(C.recv, 'for-both.txt')), 'both receive the file');
  assert.equal(fs.readFileSync(path.join(C.recv, 'for-both.txt'), 'utf8'), 'hello to both'); ok('both devices get the file');
  await until(async () => (await A.snap()).nearby.sends.filter((x) => x.label.includes('for-both') && x.state === 'done').length === 2, 'both sends show done'); ok('and both sends show as done');

  // pause and resume a running send
  const pauseBuf = crypto.randomBytes(8_000_000); const pauseFile = path.join(tmp, 'big-pause.bin'); fs.writeFileSync(pauseFile, pauseBuf);
  r = await fetch(A.api(`host/peers/${peerC.id}/send-paths`), { method: 'POST', headers: A.H(), body: JSON.stringify({ paths: [pauseFile] }) });
  assert.equal(r.status, 200);
  const pauseOffer = await until(async () => (await C.snap()).nearby.offers.find((o) => o.names.includes('big-pause.bin')), 'pause offer');
  await fetch(C.api(`host/offers/${pauseOffer.id}/accept`), { method: 'POST', headers: C.H() });
  const running = await until(async () => (await A.snap()).nearby.sends.find((x) => x.label.includes('big-pause') && x.state === 'sending' && x.sent > 0), 'send is running');
  assert.equal(running.pausable, true); ok('a file send to another SendIt can be paused');
  r = await fetch(A.api(`host/sends/${running.id}/resume`), { method: 'POST', headers: A.H() });
  assert.equal(r.status, 409); ok('resuming something that is not paused is refused');
  r = await fetch(A.api(`host/sends/${running.id}/pause`), { method: 'POST', headers: A.H() });
  assert.equal(r.status, 200);
  await sleep(600);
  const pz1 = (await A.snap()).nearby.sends.find((x) => x.id === running.id);
  assert.equal(pz1.state, 'paused'); ok('pausing shows the send as paused');
  await sleep(1800);
  const pz2 = (await A.snap()).nearby.sends.find((x) => x.id === running.id);
  assert.equal(pz2.state, 'paused'); assert.equal(pz2.sent, pz1.sent); assert.ok(pz2.sent < pz2.total); ok('nothing is sent while it is paused');
  assert.ok(!fs.existsSync(path.join(C.recv, 'big-pause.bin'))); ok('and the file is not delivered half-way');
  r = await fetch(A.api(`host/sends/${running.id}/resume`), { method: 'POST', headers: A.H() });
  assert.equal(r.status, 200);
  await until(() => fs.existsSync(path.join(C.recv, 'big-pause.bin')), 'paused file arrives after resume', 90000);
  assert.ok(fs.readFileSync(path.join(C.recv, 'big-pause.bin')).equals(pauseBuf)); ok('resuming carries on and the file arrives byte for byte');
  const pzDone = await until(async () => (await A.snap()).nearby.sends.find((x) => x.id === running.id && x.state === 'done'), 'pause send done');
  assert.equal(pzDone.sent, pzDone.total); ok('and the sender shows it as done with the right byte count');
  r = await fetch(A.api(`host/sends/${running.id}/pause`), { method: 'POST', headers: A.H() });
  assert.equal(r.status, 409); ok('a finished send cannot be paused');
  // switching off
  await fetch(B.api('host/nearby'), { method: 'POST', headers: B.H(), body: JSON.stringify({ on: false }) });
  r = await fetch(`${base}/info`);
  assert.equal(r.status, 403); ok('"Visible to nearby devices" off: B stops answering');
  console.log(`\n${pass} checks passed`);
} catch (e) {
  console.error('\nFAILED:', e.message);
  process.exitCode = 1;
} finally {
  A.child.kill(); B.child.kill(); if (C) C.child.kill();
  await sleep(300);
  try { fs.rmSync(tmp, { recursive: true, force: true }); } catch {}
}
