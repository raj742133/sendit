// SendIt web client. Plain DOM, no framework. Every string from another device goes in via textContent.
const $ = (id) => document.getElementById(id);
const base = location.pathname.replace(/[^/]*$/, ''); // "/r/<token>/"
let hostNative = false; // true in the desktop app's own window: native file pickers, drop and "show in folder"
const reveal = (id) => api(`host/reveal/${id}`, { method: 'POST' });

let state = null;
let es = null;
let seenIds = new Set(); // ids already present when we last looked
let litIds = new Set(); // arrivals not yet noticed
let firstState = true;
let unreadTitle = 0;
const expanded = new Set();
const groupsOpenText = new Set();

// ---- helpers -------------------------------------------------------------

function api(path, opts = {}) {
  return fetch(`${base}api/${path}`, {
    credentials: 'same-origin',
    ...opts,
    headers: { 'x-sendit': '1', ...(opts.body && !(opts.body instanceof Blob) ? { 'content-type': 'application/json' } : {}), ...(opts.headers || {}) },
  });
}

function h(tag, props, ...kids) {
  const n = document.createElement(tag);
  for (const [k, v] of Object.entries(props || {})) {
    if (v == null || v === false) continue;
    if (k === 'class') n.className = v;
    else if (k.startsWith('on')) n.addEventListener(k.slice(2), v);
    else if (k === 'text') n.textContent = v;
    else n.setAttribute(k, v === true ? '' : v);
  }
  for (const c of kids.flat()) if (c != null && c !== false) n.append(c.nodeType ? c : document.createTextNode(c));
  return n;
}
const icon = (id) => {
  const s = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
  s.setAttribute('class', 'ic');
  s.setAttribute('aria-hidden', 'true');
  const u = document.createElementNS('http://www.w3.org/2000/svg', 'use');
  u.setAttribute('href', `#i-${id}`);
  s.append(u);
  return s;
};

function fmtSize(n) {
  if (n < 1024) return `${n} B`;
  const u = ['KB', 'MB', 'GB', 'TB'];
  let v = n / 1024;
  let i = 0;
  while (v >= 1024 && i < u.length - 1) { v /= 1024; i++; }
  return `${v >= 100 ? v.toFixed(0) : v.toFixed(1)} ${u[i]}`;
}
function ago(t) {
  const s = Math.max(0, Math.round((Date.now() - t) / 1000));
  if (s < 10) return 'just now';
  if (s < 60) return `${s} s ago`;
  const m = Math.round(s / 60);
  if (m < 60) return `${m} min ago`;
  const hr = Math.round(m / 60);
  if (hr < 24) return `${hr} h ago`;
  return new Date(t).toLocaleDateString();
}

let toastTimer;
function toast(msg) {
  const t = $('toast');
  t.textContent = msg;
  t.classList.add('is-on');
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => t.classList.remove('is-on'), 2600);
}

async function copyText(text) {
  try {
    if (navigator.clipboard && window.isSecureContext) { await navigator.clipboard.writeText(text); return true; }
  } catch { /* fall through */ }
  const ta = h('textarea', { style: 'position:fixed;opacity:0;top:0;left:0' });
  ta.value = text;
  document.body.append(ta);
  ta.select();
  let ok = false;
  try { ok = document.execCommand('copy'); } catch { /* ignore */ }
  ta.remove();
  return ok;
}

function guessName() {
  const ua = navigator.userAgent;
  const br = /Edg\//.test(ua) ? 'Edge' : /OPR\//.test(ua) ? 'Opera' : /Firefox\//.test(ua) ? 'Firefox' : /Chrome\//.test(ua) ? 'Chrome' : /Safari\//.test(ua) ? 'Safari' : 'Browser';
  const os = /Windows/.test(ua) ? 'Windows' : /Android/.test(ua) ? 'Android' : /iPhone|iPad/.test(ua) ? 'iPhone' : /Mac OS/.test(ua) ? 'Mac' : /Linux/.test(ua) ? 'Linux' : 'device';
  return `${br} on ${os}`;
}

// ---- boot / session ------------------------------------------------------

function show(which) {
  $('join').hidden = which !== 'join';
  $('app').hidden = which !== 'app';
}
function joinPane(which) {
  $('join-ask').hidden = which !== 'ask';
  $('join-wait').hidden = which !== 'wait';
  $('join-dead').hidden = which !== 'dead';
}

async function boot() {
  const params = new URLSearchParams(location.search);
  const hk = params.get('hk');
  if (hk) {
    const r = await api('join', { method: 'POST', body: JSON.stringify({ hk, name: 'This computer' }) });
    history.replaceState(null, '', base);
    if (!r.ok) return dead('Could not open the host window. Quit and start SendIt again.');
  }
  const hello = await api('hello').then((r) => (r.ok ? r.json() : null)).catch(() => null);
  if (!hello) return dead('This link isn’t active. The host closed the room or made a new link. Ask for the current one.');
  $('join-host').textContent = hello.hostName;
  $('wait-host').textContent = hello.hostName;
  $('join-name').value = localStorage.getItem('sendit-name') || guessName();
  connect();
}

function dead(msg) {
  $('dead-msg').textContent = msg;
  joinPane('dead');
  show('join');
}

$('dead-retry').addEventListener('click', () => location.reload());

$('join-form').addEventListener('submit', async (e) => {
  e.preventDefault();
  const name = $('join-name').value.trim() || guessName();
  localStorage.setItem('sendit-name', name);
  const r = await api('join', { method: 'POST', body: JSON.stringify({ name }) });
  if (r.status === 429) return toast('Too many requests. Wait a minute and try again.');
  if (!r.ok) return dead('Could not reach the host. Check you are on the same Wi-Fi.');
  connect(true);
});

function connect(force) {
  if (es && !force) return;
  if (es) es.close();
  es = new EventSource(`${base}api/events`);
  es.addEventListener('state', (e) => {
    $('conn').hidden = true;
    setState(JSON.parse(e.data));
  });
  es.onerror = () => {
    // 401 or a closed stream: the session is gone. Otherwise the browser is retrying by itself.
    if (es.readyState === EventSource.CLOSED) { es = null; sessionGone(); } else $('conn').hidden = false;
  };
}

function sessionGone() {
  $('conn').hidden = true;
  if (state && state.me && state.me.status === 'approved') {
    state = null;
    joinPane('ask');
    show('join');
    toast('The host removed this device or made a new link.');
  } else {
    state = null;
    joinPane('ask');
    show('join');
  }
}

// ---- state -> UI ---------------------------------------------------------

function setState(s) {
  const prev = state;
  state = s;
  if (s.me.status === 'pending') { joinPane('wait'); show('join'); return; }

  show('app');
  const host = s.me.host;
  hostNative = !!(host && s.host && s.host.native);

  // arrivals not yet noticed
  const ids = new Set(s.items.map((i) => i.id));
  if (!firstState) {
    for (const i of s.items) if (!seenIds.has(i.id) && i.from !== s.me.id && !(host && i.from === 'host')) litIds.add(i.id);
  }
  for (const id of [...litIds]) if (!ids.has(id)) litIds.delete(id);
  seenIds = ids;
  firstState = false;

  renderBands(s, prev);
  renderDevices(s);
  renderRequests(s);
  renderOffers(s);
  renderNearby(s);
  renderNotify(s);
  renderUpdate(s);
  renderLists(s);
  renderFolder(s);
  updateTitle();
}

function renderBands(s, prev) {
  const host = s.me.host;
  $('linkband').hidden = !host;
  $('guestband').hidden = host;
  $('folderline').hidden = !host;
  $('empty-host').hidden = !host;
  $('empty-guest').hidden = host;
  if (host && !prev) loadLinks();
  if (!host) {
    $('gb-host').textContent = s.hostName;
    $('gb-me').textContent = `as ${s.me.name}`;
  }
}

let links = [];
let selIp = null;
async function loadLinks() {
  const r = await api('host/links');
  if (!r.ok) return;
  const j = await r.json();
  links = j.links;
  renderLink();
}
function renderLink() {
  const a = $('lb-link');
  if (!links.length) {
    a.removeAttribute('href');
    a.textContent = 'No network found. Connect to Wi-Fi.';
    $('lb-copy').disabled = true;
    $('lb-qr').disabled = true;
    return;
  }
  $('lb-copy').disabled = false;
  $('lb-qr').disabled = false;
  const cur = links.find((l) => l.ip === selIp) || links[0];
  selIp = cur.ip;
  a.href = cur.url;
  a.textContent = cur.url;
  const sel = $('ip-sel');
  $('ip-wrap').hidden = links.length < 2;
  if (sel.options.length !== links.length) {
    sel.replaceChildren(...links.map((l) => h('option', { value: l.ip }, `${l.ip} (${l.name})`)));
  }
  sel.value = selIp;
  if (!$('qrpanel').hidden) $('qr-img').src = `${base}api/host/qr.svg?ip=${encodeURIComponent(selIp)}`;
}
$('ip-sel').addEventListener('change', (e) => { selIp = e.target.value; renderLink(); });
$('lb-link').addEventListener('click', (e) => e.preventDefault());
$('lb-copy').addEventListener('click', async () => {
  const ok = await copyText($('lb-link').textContent);
  toast(ok ? 'Link copied. Paste it on the other laptop.' : 'Could not copy. Select the link and press Ctrl+C.');
});
$('lb-qr').addEventListener('click', () => {
  const p = $('qrpanel');
  p.hidden = !p.hidden;
  $('lb-qr').setAttribute('aria-expanded', String(!p.hidden));
  if (!p.hidden) renderLink();
});
$('lb-new').addEventListener('click', async () => {
  if (!confirm('Make a new link?\n\nThe current link stops working and every device on it has to ask to join again.')) return;
  const r = await api('host/rotate', { method: 'POST' });
  if (r.ok) { const j = await r.json(); location.href = j.hostPath; }
});
setInterval(() => { if (state && state.me.host) loadLinks(); }, 8000); // Wi-Fi can change under us

function renderDevices(s) {
  const ul = $('devices');
  const ds = s.devices.filter((d) => d.approved);
  ul.replaceChildren(...ds.map((d) => {
    const isMe = d.id === s.me.id;
    return h('li', { class: `dev${d.online ? '' : ' is-off'}`, title: d.online ? 'Connected' : 'Not connected right now' },
      h('span', { class: 'dot', 'aria-hidden': 'true' }),
      h('span', null, d.host ? `${d.name}` : d.name),
      isMe ? h('span', { class: 'me' }, '(you)') : d.host ? h('span', { class: 'me' }, '(host)') : null,
      s.me.host && !d.host ? h('button', { class: 'dev__x', type: 'button', 'aria-label': `Remove ${d.name}`, title: 'Remove this device', onclick: () => api(`host/devices/${d.id}/remove`, { method: 'POST' }) }, icon('x')) : null);
  }));
}

function renderRequests(s) {
  const box = $('requests');
  const pend = s.me.host ? s.devices.filter((d) => !d.approved) : [];
  box.replaceChildren(...pend.map((d) => h('div', { class: 'slip', role: 'group', 'aria-label': 'Join request' },
    h('span', { class: 'stamp stamp--alert', 'aria-hidden': 'true' }, 'Join request'),
    h('p', { class: 'slip__txt' }, h('b', null, d.name), ' is asking to connect. Only accept devices you recognise.'),
    h('div', { class: 'slip__btns' },
      h('button', { class: 'btn btn--primary', type: 'button', onclick: () => api(`host/devices/${d.id}/approve`, { method: 'POST' }) }, 'Let in'),
      h('button', { class: 'btn', type: 'button', onclick: () => api(`host/devices/${d.id}/deny`, { method: 'POST' }) }, 'Refuse')))));
}

function renderFolder(s) {
  if (!s.me.host || !s.host) return;
  $('folder-path').textContent = s.host.receiveDir;
  $('folder-open').hidden = false;
  $('folder-change').hidden = !s.host.canChooseFolder;
}
$('folder-open').addEventListener('click', () => api('host/open-folder', { method: 'POST' }));
$('folder-change').addEventListener('click', () => api('host/choose-folder', { method: 'POST' }));

// ---- lists ---------------------------------------------------------------

function groupItems(items) {
  const map = new Map();
  for (const i of items) {
    if (!map.has(i.batch)) map.set(i.batch, { batch: i.batch, items: [], from: i.from, fromName: i.fromName, at: i.at });
    map.get(i.batch).items.push(i);
  }
  return [...map.values()].map((g) => {
    g.items.sort((a, b) => (a.rel || a.name).localeCompare(b.rel || b.name, undefined, { numeric: true }));
    g.isFolder = g.items.length > 1 || (g.items[0].kind === 'file' && !!g.items[0].rel);
    g.size = g.items.reduce((n, i) => n + i.size, 0);
    g.root = g.isFolder ? g.items[0].rel.split('/')[0] : g.items[0].name;
    g.downloads = Math.max(...g.items.map((i) => i.downloads));
    g.newest = Math.max(...g.items.map((i) => i.at));
    return g;
  });
}

function renderLists(s) {
  const me = s.me.id;
  const isMine = (i) => i.from === me || (s.me.host && i.from === 'host');
  const mine = groupItems(s.items.filter(isMine));
  const theirs = groupItems(s.items.filter((i) => !isMine(i)));

  reconcile($('mine'), mine, 'm', s);
  reconcile($('theirs'), theirs, 't', s);

  // Uploads in flight from this device are rendered into the same list, on top.
  renderJobs();

  // incoming progress (others uploading to the host)
  renderArriving(s);
  animateRows = true;

  const n = theirs.length;
  $('mine-empty').hidden = mine.length > 0 || jobs.size > 0;
  $('theirs-empty').hidden = n > 0 || (s.arriving || []).some((a) => a.from !== me);
  $('in-count').hidden = n === 0;
  $('in-count').textContent = String(n).padStart(2, '0');
  const badge = $('tab-badge');
  badge.hidden = litIds.size === 0;
  badge.textContent = String(litIds.size);
}

function reconcile(ul, groups, kind, s) {
  const existing = new Map([...ul.querySelectorAll(':scope > li[data-key]')].map((li) => [li.dataset.key, li]));
  const want = new Set();
  let prevNode = [...ul.querySelectorAll(':scope > li.is-job, :scope > li.is-arriving')].pop() || null;
  groups.sort((a, b) => b.newest - a.newest);
  for (const g of groups) {
    const key = `${kind}:${g.batch}`;
    want.add(key);
    const sig = JSON.stringify([g.items.map((i) => [i.id, i.downloads, i.fromName]), expanded.has(g.batch), groupsOpenText.has(g.batch), litIds.has(g.items[0].id) || g.items.some((i) => litIds.has(i.id))]);
    let li = existing.get(key);
    const isNew = !li;
    if (!li) li = h('li', { class: 'row', 'data-key': key });
    if (li.dataset.sig !== sig) {
      li.dataset.sig = sig;
      const lit = g.items.some((i) => litIds.has(i.id));
      li.classList.toggle('is-new', lit);
      li.replaceChildren(...buildRow(g, kind, s));
      if (lit) watchSeen(li, g);
    }
    if (isNew && animateRows) li.classList.add('stamped-in');
    const wantPos = prevNode ? prevNode.nextSibling : ul.firstChild;
    if (li !== wantPos) ul.insertBefore(li, wantPos);
    prevNode = li;
  }
  for (const [k, li] of existing) if (!want.has(k)) li.remove();
}
let animateRows = false;

function buildRow(g, kind, s) {
  const isHostView = s.me.host;
  const first = g.items[0];
  const isText = first.kind === 'text';
  const mineRow = kind === 'm';
  const open = expanded.has(g.batch);

  const nameText = isText ? 'Note' : g.isFolder ? `${g.root}/` : g.items[0].name;
  const metaBits = [];
  if (isText) metaBits.push(fmtSize(first.size));
  else metaBits.push(g.isFolder ? `${g.items.length} files, ${fmtSize(g.size)}` : fmtSize(g.size));
  if (!mineRow) metaBits.push(`from ${g.fromName}`);
  const agoEl = h('span', { class: 'ago', 'data-at': String(g.at) }, ago(g.at));
  const acts = h('div', { class: 'row__acts' });

  const line = h('div', { class: 'row__line' },
    icon(isText ? 'note' : g.isFolder ? 'folder' : 'file'),
    h('div', null,
      h('div', { class: 'row__name' }, nameText),
      h('div', { class: 'meta' }, ...metaBits.map((m) => h('span', null, m)), agoEl, h('span', { class: 'stamp stamp--alert stamp-new' }, 'New'),
        mineRow && g.downloads > 0 ? h('span', { class: 'stamp stamp--ok' }, g.downloads > 1 && !g.isFolder ? `Collected ×${g.downloads}` : 'Collected') : null,
        mineRow && g.downloads === 0 ? h('span', null, 'Waiting to be picked up') : null)),
    acts);

  if (isText) {
    acts.append(h('button', { class: 'btn btn--sm', type: 'button', onclick: async () => toast((await copyText(first.text)) ? 'Copied' : 'Could not copy') }, icon('copy'), 'Copy'));
  } else if (!mineRow) {
    if (g.isFolder) {
      acts.append(h('button', { class: 'btn btn--sm expander', type: 'button', 'aria-expanded': String(open), onclick: () => { toggle(expanded, g.batch); renderLists(state); } }, icon('chev'), open ? 'Hide files' : 'Files'));
      if (hostNative && isHostView) acts.append(h('button', { class: 'btn btn--sm btn--primary', type: 'button', onclick: () => reveal(first.id) }, icon('folder'), 'Show'));
      else acts.append(h('a', { class: 'btn btn--sm btn--primary', href: `${base}api/batches/${g.batch}/zip`, onclick: () => markSeen(g) }, icon('down'), '.zip'));
    } else if (hostNative && isHostView) {
      acts.append(h('button', { class: 'btn btn--sm btn--primary', type: 'button', onclick: () => { reveal(first.id); markSeen(g); } }, icon('folder'), 'Show in folder'));
    } else {
      acts.append(h('a', { class: 'btn btn--sm btn--primary', href: `${base}api/items/${first.id}/file`, download: first.name, onclick: () => markSeen(g) }, icon('down'), 'Download'));
    }
  } else if (g.isFolder) {
    acts.append(h('button', { class: 'btn btn--sm expander', type: 'button', 'aria-expanded': String(open), onclick: () => { toggle(expanded, g.batch); renderLists(state); } }, icon('chev'), open ? 'Hide files' : 'Files'));
  }
  const canRemove = mineRow || isHostView;
  if (canRemove) {
    acts.append(h('button', { class: 'btn btn--sm btn--bare', type: 'button', 'aria-label': `Remove ${nameText} from the list`, title: 'Remove from the list. Files already saved stay where they are.', onclick: () => removeGroup(g) }, icon('x')));
  }

  const out = [line];
  if (isText) {
    const longText = first.text.length > 320 || first.text.split('\n').length > 5;
    const openT = groupsOpenText.has(g.batch);
    out.push(h('div', { class: 'row__body' },
      h('div', { class: `row__text${openT ? ' is-open' : ''}` }, first.text),
      longText ? h('button', { class: 'btn btn--sm btn--bare', type: 'button', style: 'justify-self:start', onclick: () => { toggle(groupsOpenText, g.batch); renderLists(state); } }, openT ? 'Show less' : 'Show all') : null));
  }
  if (g.isFolder && open) {
    out.push(h('ul', { class: 'files' }, ...g.items.map((i) => h('li', null,
      h('span', null, i.rel.split('/').slice(1).join('/') || i.name),
      h('span', { class: 'sz' }, fmtSize(i.size)),
      !mineRow && !(hostNative && isHostView) ? h('a', { class: 'btn btn--sm btn--bare', href: `${base}api/items/${i.id}/file`, download: i.name, 'aria-label': `Download ${i.name}`, onclick: () => markSeen(g) }, icon('down')) : h('span')))));
  }
  return out;
}

function toggle(set, k) { set.has(k) ? set.delete(k) : set.add(k); }

async function removeGroup(g) {
  await Promise.all(g.items.map((i) => api(`items/${i.id}`, { method: 'DELETE' })));
}

// "Lit until noticed": a new arrival stays highlighted until you hover it, click it,
// or the window is focused and it has been on screen for a couple of seconds.
const watchers = new WeakMap();
function watchSeen(li, g) {
  if (watchers.has(li)) return;
  const done = () => { markSeen(g); cleanup(); };
  let timer = null;
  const io = new IntersectionObserver((entries) => {
    const vis = entries[0].isIntersecting;
    clearTimeout(timer);
    if (vis && document.hasFocus() && !document.hidden) timer = setTimeout(done, 2500);
  }, { threshold: 0.6 });
  io.observe(li);
  const cleanup = () => { io.disconnect(); clearTimeout(timer); li.removeEventListener('pointerenter', done); li.removeEventListener('focusin', done); watchers.delete(li); };
  li.addEventListener('pointerenter', done);
  li.addEventListener('focusin', done);
  window.addEventListener('focus', () => { io.disconnect(); io.observe(li); }, { once: true });
  watchers.set(li, cleanup);
}
function markSeen(g) {
  let changed = false;
  for (const i of g.items) changed = litIds.delete(i.id) || changed;
  if (changed && state) { renderLists(state); updateTitle(); }
}

function updateTitle() {
  unreadTitle = litIds.size;
  document.title = unreadTitle ? `(${unreadTitle}) SendIt` : 'SendIt';
}

setInterval(() => {
  document.querySelectorAll('.ago').forEach((el) => { el.textContent = ago(Number(el.dataset.at)); });
}, 30000);

// ---- arriving (others uploading to this room) -----------------------------

function renderArriving(s) {
  const ul = $('theirs');
  const mineId = s.me.id;
  const list = (s.arriving || []).filter((a) => a.from !== mineId);
  const keep = new Set(list.map((a) => `a:${a.id}`));
  ul.querySelectorAll(':scope > li.is-arriving').forEach((li) => { if (!keep.has(li.dataset.key)) li.remove(); });
  for (const a of list) {
    const key = `a:${a.id}`;
    let li = ul.querySelector(`:scope > li[data-key="${key}"]`);
    const pct = a.size ? Math.min(100, Math.round((a.got / a.size) * 100)) : 0;
    if (!li) {
      li = h('li', { class: 'row is-arriving', 'data-key': key },
        h('div', { class: 'row__line' }, icon('file'),
          h('div', null, h('div', { class: 'row__name' }, a.name), h('div', { class: 'meta' }, h('span', { class: 'm1' }), h('span', { class: 'stamp stamp--ink' }, 'Arriving'))),
          h('span')),
        h('div', { class: 'bar' }, h('i')));
      ul.prepend(li);
    }
    li.querySelector('.m1').textContent = `from ${a.fromName}, ${fmtSize(a.got)} of ${fmtSize(a.size)}`;
    li.querySelector('.bar > i').style.setProperty('--p', String(pct / 100));
  }
  if (list.length) $('theirs-empty').hidden = true;
}

// ---- sending -------------------------------------------------------------

const jobs = new Map(); // batch -> { batch, name, files:[{file, rel, loaded, state, xhr}], total, folder }
const MAX_PARALLEL = 3;
let running = 0;
const rand = () => Array.from(crypto.getRandomValues(new Uint8Array(6)), (b) => b.toString(16).padStart(2, '0')).join('');

function enqueue(batchSpec) {
  // batchSpec: { name, folder, files: [{file, rel}] }
  const batch = rand();
  const files = batchSpec.files.map((f) => ({ file: f.file, rel: f.rel || '', loaded: 0, state: 'queued', xhr: null }));
  if (!files.length) return;
  jobs.set(batch, { batch, name: batchSpec.name, folder: batchSpec.folder, files, total: files.reduce((n, f) => n + f.file.size, 0), failed: 0, startedAt: Date.now() });
  renderJobs();
  pump();
}

function pump() {
  while (running < MAX_PARALLEL) {
    let next = null;
    for (const j of jobs.values()) { next = j.files.find((f) => f.state === 'queued'); if (next) { next.job = j; break; } }
    if (!next) return;
    sendOne(next, next.job);
  }
}

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

// A dropped connection (Wi-Fi blip, phone sleeping) does not lose the file: the server keeps what arrived,
// and the page asks how much that was and sends the rest.
function sendOne(f, job) {
  running++;
  f.state = 'sending';
  f.uid = `u${rand()}${rand()}`.replace(/[^A-Za-z0-9_-]/g, 'x');
  f.tries = 0;
  attempt(f, job, 0);
}

function attempt(f, job, offset) {
  const q = new URLSearchParams({ name: f.file.name, rel: f.rel, batch: job.batch, uid: f.uid, offset: String(offset), total: String(f.file.size) });
  const x = new XMLHttpRequest();
  f.xhr = x;
  x.open('PUT', `${base}api/upload?${q}`);
  x.setRequestHeader('x-sendit', '1');
  x.upload.onprogress = (e) => { f.loaded = offset + e.loaded; f.reconnecting = false; throttleJobs(); };
  const finish = (ok) => {
    running--;
    f.reconnecting = false;
    f.state = ok ? 'done' : f.state === 'cancelled' ? 'cancelled' : 'error';
    if (ok) f.loaded = f.file.size;
    if (f.state === 'error') job.failed++;
    renderJobs();
    afterFile(job);
    pump();
  };
  const again = async (wait) => {
    if (f.state === 'cancelled') return finish(false);
    if (++f.tries > 14) return finish(false);
    f.reconnecting = true;
    renderJobs();
    await sleep(wait ?? Math.min(800 * f.tries, 5000));
    if (f.state === 'cancelled') return finish(false);
    const r = await fetch(`${base}api/upload-status?uid=${f.uid}`, { credentials: 'same-origin', headers: { 'x-sendit': '1' } }).catch(() => null);
    if (!r) return again();
    if (r.status === 401 || r.status === 403) return finish(false);
    if (!r.ok) return again();
    const st = await r.json().catch(() => null);
    if (!st || st.busy) return again(1000);
    attempt(f, job, Math.min(st.have || 0, f.file.size));
  };
  x.onload = async () => {
    if (x.status === 201) return finish(true);
    if (x.status === 409) {
      let body = {};
      try { body = JSON.parse(x.responseText); } catch {}
      return body.error === 'busy' ? again(1000) : attempt(f, job, Math.min(body.have || 0, f.file.size));
    }
    finish(false);
  };
  x.onerror = () => again();
  x.onabort = () => finish(false);
  x.send(offset ? f.file.slice(offset) : f.file);
}

function afterFile(job) {
  if (job.files.every((f) => f.state === 'done' || f.state === 'cancelled')) {
    setTimeout(() => { jobs.delete(job.batch); renderJobs(); if (state) renderLists(state); }, 900);
  }
}

let jobsRaf = 0;
function throttleJobs() { if (!jobsRaf) jobsRaf = requestAnimationFrame(() => { jobsRaf = 0; renderJobs(); }); }

function renderJobs() {
  const ul = $('mine');
  const keep = new Set([...jobs.keys()].map((b) => `j:${b}`));
  ul.querySelectorAll(':scope > li.is-job').forEach((li) => { if (!keep.has(li.dataset.key)) li.remove(); });
  let after = null;
  for (const j of jobs.values()) {
    const key = `j:${j.batch}`;
    let li = ul.querySelector(`:scope > li[data-key="${key}"]`);
    if (!li) {
      li = h('li', { class: 'row is-job', 'data-key': key });
      li.innerHTML = '';
      li.append(
        h('div', { class: 'row__line' }, icon('up'), h('div', null, h('div', { class: 'row__name' }), h('div', { class: 'meta' }, h('span', { class: 'jm' }), h('span', { class: 'stamp stamp--ink js' }))), h('div', { class: 'row__acts' })),
        h('div', { class: 'bar' }, h('i')));
    }
    const sent = j.files.reduce((n, f) => n + Math.min(f.loaded, f.file.size), 0);
    const doneN = j.files.filter((f) => f.state === 'done').length;
    const errN = j.files.filter((f) => f.state === 'error').length;
    const pct = j.total ? Math.min(100, Math.round((sent / j.total) * 100)) : 100;
    const finished = doneN + j.files.filter((f) => f.state === 'cancelled').length === j.files.length;
    li.querySelector('.row__name').textContent = j.folder ? `${j.name}/` : j.name;
    li.querySelector('.jm').textContent = j.folder
      ? `${doneN} of ${j.files.length} files, ${fmtSize(sent)} of ${fmtSize(j.total)}`
      : `${fmtSize(sent)} of ${fmtSize(j.total)}`;
    const st = li.querySelector('.js');
    st.className = `stamp js ${errN ? 'stamp--alert' : finished ? 'stamp--ok' : 'stamp--ink'}`;
    st.textContent = errN ? 'Failed' : finished ? 'Sent' : j.files.some((f) => f.reconnecting) ? 'Reconnecting' : 'Sending';
    li.querySelector('.bar > i').style.setProperty('--p', String(pct / 100));
    const acts = li.querySelector('.row__acts');
    acts.replaceChildren();
    if (errN) acts.append(h('button', { class: 'btn btn--sm', type: 'button', onclick: () => retry(j) }, icon('refresh'), 'Retry'));
    if (!finished) acts.append(h('button', { class: 'btn btn--sm btn--bare', type: 'button', 'aria-label': `Cancel ${j.name}`, onclick: () => cancel(j) }, icon('x')));
    if (errN && finished === false) { /* keep visible until retried or cancelled */ }
    const pos = after ? after.nextSibling : ul.firstChild;
    if (li !== pos) ul.insertBefore(li, pos);
    after = li;
  }
  $('mine-empty').hidden = !!ul.querySelector(':scope > li');
}

function retry(j) {
  j.files.forEach((f) => { if (f.state === 'error') { f.state = 'queued'; f.loaded = 0; } });
  j.failed = 0;
  renderJobs();
  pump();
}
function cancel(j) {
  j.files.forEach((f) => {
    if (f.state === 'queued') f.state = 'cancelled';
    else if (f.state === 'sending') { f.state = 'cancelled'; f.xhr && f.xhr.abort(); }
    else if (f.state === 'error') f.state = 'cancelled';
  });
  jobs.delete(j.batch);
  renderJobs();
}

window.addEventListener('beforeunload', (e) => { if (running > 0) { e.preventDefault(); e.returnValue = ''; } });

// ---- picking and dropping ------------------------------------------------

function sendFileList(fileList) {
  const files = [...fileList].filter((f) => f.size >= 0);
  for (const f of files) enqueue({ name: f.name, folder: false, files: [{ file: f, rel: '' }] });
}

function sendFolderInput(fileList) {
  const files = [...fileList];
  if (!files.length) return;
  const root = (files[0].webkitRelativePath || files[0].name).split('/')[0];
  enqueue({ name: root, folder: true, files: files.map((f) => ({ file: f, rel: f.webkitRelativePath || f.name })) });
}

async function walkEntry(entry, out, prefix) {
  if (entry.isFile) {
    const file = await new Promise((res, rej) => entry.file(res, rej));
    out.push({ file, rel: prefix + entry.name });
  } else if (entry.isDirectory) {
    const reader = entry.createReader();
    for (;;) {
      const batch = await new Promise((res, rej) => reader.readEntries(res, rej));
      if (!batch.length) break;
      for (const e of batch) await walkEntry(e, out, `${prefix}${entry.name}/`);
    }
  }
}

async function handleDrop(dt) {
  const entries = [...(dt.items || [])].map((i) => (i.kind === 'file' && i.webkitGetAsEntry ? i.webkitGetAsEntry() : null)).filter(Boolean);
  if (!entries.length) { sendFileList(dt.files); return; }
  for (const e of entries) {
    if (e.isDirectory) {
      const out = [];
      try { await walkEntry(e, out, ''); } catch { toast(`Could not read ${e.name}`); continue; }
      if (out.length) enqueue({ name: e.name, folder: true, files: out });
      else toast(`${e.name} is empty`);
    } else {
      const out = [];
      await walkEntry(e, out, '');
      out.forEach((o) => enqueue({ name: o.file.name, folder: false, files: [{ file: o.file, rel: '' }] }));
    }
  }
}

const drop = $('drop');
let dragDepth = 0;
const hasFiles = (e) => e.dataTransfer && [...e.dataTransfer.types].includes('Files');
window.addEventListener('dragenter', (e) => { if (!hasFiles(e)) return; e.preventDefault(); dragDepth++; drop.classList.add('is-over'); showTab('send'); });
window.addEventListener('dragover', (e) => { if (hasFiles(e)) { e.preventDefault(); hoverPeer(peerCardAt(e.clientX, e.clientY)); } });
window.addEventListener('dragleave', (e) => { if (!hasFiles(e)) return; dragDepth = Math.max(0, dragDepth - 1); if (!dragDepth) { drop.classList.remove('is-over'); hoverPeer(null); } });
window.addEventListener('drop', (e) => {
  if (!hasFiles(e)) return;
  e.preventDefault();
  dragDepth = 0;
  drop.classList.remove('is-over');
  hoverPeer(null);
  if (!state || state.me.status !== 'approved') return;
  const card = peerCardAt(e.clientX, e.clientY);
  if (card && state.me.host) { dropOnPeer(card.dataset.id, e.dataTransfer); return; }
  handleDrop(e.dataTransfer);
});

async function nativePick(kind) {
  const r = await api('host/pick', { method: 'POST', body: JSON.stringify({ kind }) }).catch(() => null);
  if (!r || !r.ok) return toast('Could not open the file picker.');
  const { added } = await r.json();
  if (added) toast(`Ready for the other laptop: ${added} file${added === 1 ? '' : 's'}`);
}
$('pick-files').addEventListener('click', (e) => { e.stopPropagation(); hostNative ? nativePick('files') : $('file-input').click(); });
$('pick-folder').addEventListener('click', (e) => { e.stopPropagation(); hostNative ? nativePick('folder') : $('folder-input').click(); });
$('file-input').addEventListener('change', (e) => { sendFileList(e.target.files); e.target.value = ''; });
$('folder-input').addEventListener('change', (e) => { sendFolderInput(e.target.files); e.target.value = ''; });
drop.addEventListener('keydown', (e) => { if ((e.key === 'Enter' || e.key === ' ') && e.target === drop) { e.preventDefault(); $('pick-files').click(); } });

// Paste a screenshot or copied files anywhere (text goes to the note box).
window.addEventListener('paste', (e) => {
  if (!state || state.me.status !== 'approved') return;
  const files = [...(e.clipboardData?.files || [])];
  if (!files.length) return;
  e.preventDefault();
  files.forEach((f, i) => {
    const named = f.name && f.name !== 'image.png' ? f : new File([f], `Pasted ${new Date().toISOString().slice(0, 19).replace(/[T:]/g, '-')}${files.length > 1 ? `-${i + 1}` : ''}.${(f.type.split('/')[1] || 'bin').replace('jpeg', 'jpg')}`, { type: f.type });
    enqueue({ name: named.name, folder: false, files: [{ file: named, rel: '' }] });
  });
});

// ---- notes ---------------------------------------------------------------

const note = $('note');
const autosize = () => { note.style.height = 'auto'; note.style.height = `${Math.min(note.scrollHeight, window.innerHeight * 0.4)}px`; };
note.addEventListener('input', autosize);
note.addEventListener('keydown', (e) => { if (e.key === 'Enter' && (e.ctrlKey || e.metaKey)) { e.preventDefault(); $('note-form').requestSubmit(); } });
$('note-form').addEventListener('submit', async (e) => {
  e.preventDefault();
  const text = note.value;
  if (!text.trim()) return note.focus();
  $('note-send').disabled = true;
  const r = await api('text', { method: 'POST', body: JSON.stringify({ text }) }).catch(() => null);
  $('note-send').disabled = false;
  if (r && r.ok) { note.value = ''; autosize(); toast('Note sent'); } else toast('Could not send the note. Is the other laptop still connected?');
});

// ---- tabs (narrow screens) ----------------------------------------------

function showTab(name) {
  $('sheets').dataset.tab = name;
  for (const t of document.querySelectorAll('.tab')) t.setAttribute('aria-selected', String(t.dataset.tab === name));
}
document.querySelectorAll('.tab').forEach((t) => t.addEventListener('click', () => showTab(t.dataset.tab)));

boot();

// ---- nearby devices (LocalSend-compatible) ----------------------------------

const peerEls = new Map(); // id -> <li>
const picked = new Set(); // peer ids ticked for sending the same files to several devices
const offerEls = new Map();
let peers = [];

const peerIcon = (t) => (t === 'mobile' ? 'phone' : t === 'web' ? 'globe' : 'laptop');
const bytesLabel = (n) => fmtSize(n);

function peerCardAt(x, y) {
  const el = document.elementFromPoint(x, y);
  return el && el.closest ? el.closest('.peer') : null;
}
let hovered = null;
function hoverPeer(card) {
  if (hovered === card) return;
  if (hovered) hovered.classList.remove('is-target');
  hovered = card;
  if (card) card.classList.add('is-target');
  drop.classList.toggle('is-dim', !!card);
}

// Speed is smoothed over the last few polls so the number does not jump around.
const speeds = new Map();
function speedOf(send) {
  const now = performance.now();
  let s = speeds.get(send.id);
  if (!s) { s = { t: now, sent: send.sent, bps: 0 }; speeds.set(send.id, s); }
  const dt = (now - s.t) / 1000;
  if (dt >= 0.5 && send.sent >= s.sent) {
    const inst = (send.sent - s.sent) / dt;
    s.bps = s.bps ? s.bps * 0.65 + inst * 0.35 : inst;
    s.t = now;
    s.sent = send.sent;
  }
  return s.bps;
}
function fmtEta(sec) {
  if (!isFinite(sec) || sec < 0) return '';
  if (sec < 60) return `${Math.max(1, Math.round(sec))} s left`;
  if (sec < 3600) return `${Math.floor(sec / 60)} min ${String(Math.round(sec % 60)).padStart(2, '0')} s left`;
  return `${Math.floor(sec / 3600)} h ${String(Math.round((sec % 3600) / 60)).padStart(2, '0')} min left`;
}

function sendStatus(send) {
  const pct = send.total ? Math.min(100, Math.round((send.sent / send.total) * 100)) : 0;
  switch (send.state) {
    case 'waiting': return { cls: 'wait', text: `Waiting for them to accept ${send.label}…`, p: null };
    case 'sending': {
      const bps = speedOf(send);
      const bits = [`Sending ${send.label}  ${pct}%`];
      if (bps > 1024) { bits.push(`${fmtSize(Math.round(bps))}/s`); const eta = fmtEta((send.total - send.sent) / bps); if (eta && pct < 100) bits.push(eta); }
      return { cls: 'go', text: bits.join(' · '), p: send.total ? send.sent / send.total : 0 };
    }
    case 'paused': return { cls: 'wait', text: `Paused ${send.label}  ${send.total ? Math.min(100, Math.round((send.sent / send.total) * 100)) : 0}%. Resume to carry on where it stopped.`, p: send.total ? send.sent / send.total : 0 };
    case 'cancelled': return { cls: 'bad', text: 'Cancelled.', p: null };
    case 'pin': return { cls: 'wait', text: 'This device asks for a PIN. Type it to send.', p: null };
    case 'done': return { cls: 'ok', text: `Sent ${send.label}`, p: 1 };
    case 'declined': return { cls: 'bad', text: 'They declined.', p: null };
    case 'busy': return { cls: 'bad', text: 'They are busy. Try again in a moment.', p: null };
    case 'pin': return { cls: 'bad', text: 'This device needs a PIN, which SendIt does not support yet.', p: null };
    default: return { cls: 'bad', text: 'Could not send. Is the device still there?', p: null };
  }
}

function buildPeer(p) {
  const li = h('li', { class: 'peer peer--in', 'data-id': p.id },
    h('div', { class: 'peer__top' },
      h('span', { class: 'peer__icon' }, icon(peerIcon(p.type))),
      h('div', { class: 'peer__txt' }, h('b', { class: 'peer__name' }), h('span', { class: 'peer__sub typed' })),
      h('label', { class: 'peer__pick', title: 'Select several devices to send the same files to all of them', hidden: true },
        h('input', { type: 'checkbox', 'aria-label': 'Select this device' }), 'Select')),
    h('div', { class: 'peer__btns' },
      h('button', { class: 'btn btn--sm btn--primary', type: 'button', 'data-act': 'files' }, icon('up'), 'Send files'),
      h('button', { class: 'btn btn--sm', type: 'button', 'data-act': 'folder' }, icon('folder'), 'Folder'),
      h('button', { class: 'btn btn--sm', type: 'button', 'data-act': 'text' }, icon('note'), 'Text'),
      h('button', { class: 'btn btn--sm peer__trust', type: 'button', 'data-act': 'trust', hidden: true }),
      h('button', { class: 'btn btn--sm', type: 'button', 'data-act': 'clip', title: 'Send whatever you last copied' }, icon('note'), 'Clipboard')),
    h('form', { class: 'peer__text', hidden: true },
      h('textarea', { rows: '3', maxlength: '20000', placeholder: 'Type or paste a message', 'aria-label': 'Message to send' }),
      h('div', { class: 'peer__textbtns' },
        h('button', { class: 'btn btn--sm', type: 'button', 'data-act': 'paste' }, 'Paste clipboard'),
        h('button', { class: 'btn btn--sm btn--primary', type: 'submit' }, 'Send text'))),
    h('div', { class: 'peer__status', hidden: true },
      h('span', { class: 'peer__spin', 'aria-hidden': 'true' }),
      h('span', { class: 'peer__check', 'aria-hidden': 'true' }, icon('check')),
      h('span', { class: 'peer__msg' }),
      h('span', { class: 'peer__acts' },
        h('button', { class: 'btn btn--sm btn--bare peer__pause', type: 'button', hidden: true }, 'Pause'),
        h('button', { class: 'btn btn--sm btn--bare peer__cancel', type: 'button', hidden: true }, icon('x'), 'Cancel')),
      h('form', { class: 'peer__pin', hidden: true, autocomplete: 'off' },
        h('input', { type: 'text', maxlength: '16', placeholder: 'PIN', 'aria-label': 'PIN for this device', autocomplete: 'off', spellcheck: 'false' }),
        h('button', { class: 'btn btn--sm btn--primary', type: 'submit' }, 'Send')),
      h('div', { class: 'bar' }, h('i'))));
  li.querySelector('.peer__pin').addEventListener('submit', (e) => {
    e.preventDefault();
    const input = e.target.querySelector('input');
    const pin = input.value.trim();
    if (!pin) return input.focus();
    input.value = '';
    const files = pendingFiles.get(li.dataset.id);
    if (files) { pendingFiles.delete(li.dataset.id); sendFilesToPeer(li.dataset.id, files, pin); }
    else if (li.dataset.send) api(`${nbp()}sends/${li.dataset.send}/pin`, { method: 'POST', body: JSON.stringify({ pin }) }).catch(() => {});
  });
  li.addEventListener('animationend', (e) => { if (e.animationName === 'peerIn') li.classList.remove('peer--in'); });
  li.querySelector('.peer__cancel').addEventListener('click', () => { if (li.dataset.send) api(`${nbp()}sends/${li.dataset.send}/cancel`, { method: 'POST' }).catch(() => {}); });
  li.querySelector('.peer__pause').addEventListener('click', () => {
    if (li.dataset.send) api(`host/sends/${li.dataset.send}/${li.dataset.paused === '1' ? 'resume' : 'pause'}`, { method: 'POST' }).catch(() => {});
  });
  li.querySelector('.peer__pick input').addEventListener('change', (e) => {
    if (e.target.checked) picked.add(li.dataset.id); else picked.delete(li.dataset.id);
    li.classList.toggle('is-picked', e.target.checked);
    renderMulti();
  });
  const tf = li.querySelector('.peer__text');
  li.querySelector('[data-act=text]').addEventListener('click', () => { tf.hidden = !tf.hidden; if (!tf.hidden) tf.querySelector('textarea').focus(); });
  li.querySelector('[data-act=paste]').addEventListener('click', async () => {
    try { const t = await navigator.clipboard.readText(); if (t) tf.querySelector('textarea').value = t; else toast('The clipboard is empty.'); }
    catch { toast('Could not read the clipboard. Paste into the box with Ctrl+V instead.'); }
  });
  tf.addEventListener('submit', async (e) => {
    e.preventDefault();
    const ta = tf.querySelector('textarea');
    const text = ta.value;
    if (!text.trim()) return ta.focus();
    const r = await api(`${nbp()}peers/${li.dataset.id}/send-text`, { method: 'POST', body: JSON.stringify({ text }) }).catch(() => null);
    if (r && r.ok) { ta.value = ''; tf.hidden = true; } else toast('Could not send the text. Is the device still there?');
  });
  li.querySelector('[data-act=clip]').addEventListener('click', async () => {
    let r = null;
    if (state && state.me && state.me.host) r = await api(`host/peers/${li.dataset.id}/send-clipboard`, { method: 'POST' }).catch(() => null);
    else {
      let text = '';
      try { text = await navigator.clipboard.readText(); } catch { return toast('Could not read the clipboard. Use Text and paste with Ctrl+V.'); }
      if (!text.trim()) return toast('The clipboard is empty.');
      r = await api(`${nbp()}peers/${li.dataset.id}/send-text`, { method: 'POST', body: JSON.stringify({ text }) }).catch(() => null);
    }
    if (r && r.ok) toast('Clipboard sent.'); else toast('Nothing to send, or the device is gone. Copy something first.');
  });
  li.querySelector('[data-act=trust]').addEventListener('click', async () => {
    const on = li.dataset.trusted !== '1';
    if (on && !confirm(`Trust ${li.querySelector('.peer__name').textContent}?\n\nOnly do this if that device shows the code ${li.dataset.code} under "Your code". A trusted device can send you files without asking you.`)) return;
    const r = await api(`host/peers/${li.dataset.id}/trust`, { method: 'POST', body: JSON.stringify({ on }) }).catch(() => null);
    if (!r || !r.ok) toast('Could not change that. Is the device still there?');
  });
  li.querySelector('[data-act=files]').addEventListener('click', () => pickForPeer(li.dataset.id, 'files'));
  li.querySelector('[data-act=folder]').addEventListener('click', () => pickForPeer(li.dataset.id, 'folder'));
  return li;
}

function updatePeer(li, p, send) {
  const tb = li.querySelector('[data-act=trust]');
  li.dataset.code = p.code || '';
  li.dataset.trusted = p.trusted ? '1' : '0';
  tb.hidden = !p.code || !state.me.host;
  tb.textContent = p.trusted ? 'Trusted \u2713 Stop' : `Trust (${p.code})`;
  li.querySelector('.peer__name').textContent = p.name;
  li.querySelector('.peer__sub').textContent = `${p.ip ? `${p.ip} · ` : ''}${p.secure ? 'encrypted' : 'not encrypted'}`;
  li.title = `${p.name}${p.model ? ` (${p.model})` : ''}${p.ip ? ` · ${p.ip}` : ''}`;
  const box = li.querySelector('.peer__status');
  li.querySelector('.peer__pick').hidden = !state.me.host;
  const busy = send && (send.state === 'waiting' || send.state === 'sending' || send.state === 'pin' || send.state === 'paused');
  const pz = li.querySelector('.peer__pause');
  pz.hidden = !(send && send.pausable && state.me.host && (send.state === 'sending' || send.state === 'paused'));
  pz.textContent = send && send.state === 'paused' ? 'Resume' : 'Pause';
  li.dataset.paused = send && send.state === 'paused' ? '1' : '0';
  const needPin = send && send.state === 'pin';
  const pinForm = li.querySelector('.peer__pin');
  if (pinForm.hidden === needPin) { pinForm.hidden = !needPin; if (needPin) pinForm.querySelector('input').focus(); }
  li.querySelectorAll('.peer__btns .btn').forEach((b) => { b.disabled = !!busy; });
  box.hidden = !send;
  const cx = li.querySelector('.peer__cancel');
  cx.hidden = !busy;
  if (busy) li.dataset.send = send.id; else delete li.dataset.send;
  if (send) {
    const st = sendStatus(send);
    const was = box.dataset.state;
    box.dataset.state = st.cls;
    li.querySelector('.peer__msg').textContent = st.text;
    const bar = box.querySelector('.bar i');
    bar.style.setProperty('--p', st.p == null ? 0 : st.p);
    box.classList.toggle('is-indet', st.p == null && st.cls === 'wait');
    if (was !== st.cls && st.cls === 'bad') { li.classList.remove('is-shake'); void li.offsetWidth; li.classList.add('is-shake'); }
  }
}

// Nearby actions go through the host's own routes, or the shared ones when this page is an approved phone.
const nbp = () => (state && state.me && state.me.host ? 'host/' : 'nearby/');

// ---- history (host only) ---------------------------------------------------
let histBusy = false;
let histLast = 0;
let histDir = 'received';
const fmtWhen = (ms) => new Date(ms).toLocaleString([], { dateStyle: 'medium', timeStyle: 'short' });
const dayLabel = (ms) => {
  const d = new Date(ms), t = new Date();
  const same = (a, b) => a.toDateString() === b.toDateString();
  if (same(d, t)) return 'Today';
  const y = new Date(t); y.setDate(t.getDate() - 1);
  return same(d, y) ? 'Yesterday' : d.toLocaleDateString([], { weekday: 'long', day: 'numeric', month: 'long' });
};
const seenKey = 'sendit.historySeen';
async function loadHistory() {
  const d = $('history');
  if (histBusy || Date.now() - histLast < 1200) return;
  histBusy = true;
  try {
    if (localStorage.getItem(seenKey) === null) localStorage.setItem(seenKey, String(Date.now()));
    const seen = Number(localStorage.getItem(seenKey));
    const q = `q=${encodeURIComponent($('hist-q').value)}&dir=${histDir}&since=${seen}`;
    const r = await api(`host/history?${q}`).then((x) => x.json());
    histLast = Date.now();
    $('hist-n-received').textContent = r.received ? `(${r.received})` : '';
    $('hist-n-sent').textContent = r.sent ? `(${r.sent})` : '';
    // "new" means received since the list was last open.
    const nb = $('hist-new');
    nb.hidden = !r.fresh || d.open;
    nb.textContent = `${r.fresh} new`;
    if (!d.open) return;
    const ul = $('hist-list');
    ul.replaceChildren();
    if (!r.entries.length) ul.append(h('li', { class: 'hist__none' }, histDir === 'received' ? 'Nothing received yet. Files and notes from other devices will be listed here.' : 'Nothing here yet.'));
    let day = '';
    for (const e of r.entries) {
      const dl = dayLabel(e.at);
      if (dl !== day) { day = dl; ul.append(h('li', { class: 'hist__day' }, dl)); }
      const li = h('li', { class: e.dir === 'received' && e.at > seen ? 'is-new' : '' },
        h('span', { class: 'hist__dir', title: e.dir === 'sent' ? 'Sent' : 'Received' }, e.dir === 'sent' ? '↑' : '↓'),
        h('div', { class: 'hist__txt' }, h('b', { title: e.name }, e.kind === 'text' ? `“${e.name}”` : e.name),
          h('span', {}, `${e.dir === 'sent' ? 'to' : 'from'} ${e.peer || 'a device'} · ${e.kind === 'text' ? 'note' : fmtSize(e.size)} · ${new Date(e.at).toLocaleTimeString([], { timeStyle: 'short' })}`)));
      if (e.here) {
        if (e.kind === 'file') li.append(h('button', { class: 'btn btn--sm btn--bare', type: 'button', onclick: async () => {
          const x = await api(`host/history/${e.id}/open`, { method: 'POST' }).catch(() => null);
          if (x && x.status === 403) toast('SendIt does not start programs from here. Use Show to find it.');
          else if (!x || !x.ok) toast('Could not open it. The file may have moved.');
        } }, 'Open'));
        li.append(h('button', { class: 'btn btn--sm btn--bare', type: 'button', onclick: () => api(`host/history/${e.id}/reveal`, { method: 'POST' }).catch(() => {}) }, 'Show'));
        const sel = h('select', { 'aria-label': 'Send again to', hidden: true });
        const again = h('button', { class: 'btn btn--sm', type: 'button' }, 'Send again');
        again.addEventListener('click', () => {
          sel.replaceChildren(h('option', { value: '' }, 'Send to…'), ...peers.map((p) => h('option', { value: p.id }, p.name)));
          if (!peers.length) return toast('No nearby device to send to right now.');
          sel.hidden = !sel.hidden;
        });
        sel.addEventListener('change', async () => {
          if (!sel.value) return;
          const x = await api(`host/history/${e.id}/resend`, { method: 'POST', body: JSON.stringify({ peer: sel.value }) }).catch(() => null);
          sel.hidden = true;
          if (!x || !x.ok) toast('Could not send it again. The file may have moved.');
        });
        li.append(again, sel);
      }
      ul.append(li);
    }
  } catch { /* offline: leave the old list */ } finally { histBusy = false; }
}
$('history').addEventListener('toggle', () => {
  histLast = 0;
  if (!$('history').open) localStorage.setItem(seenKey, String(Date.now()));
  loadHistory();
});
$('hist-q').addEventListener('input', () => { histLast = 0; loadHistory(); });
for (const b of document.querySelectorAll('.seg__b')) {
  b.addEventListener('click', () => {
    histDir = b.dataset.dir;
    for (const o of document.querySelectorAll('.seg__b')) o.setAttribute('aria-selected', String(o === b));
    histLast = 0;
    loadHistory();
  });
}
$('hist-clear').addEventListener('click', async () => { if (confirm('Clear the history of transfers on this PC? Your files are not touched.')) { await api('host/history', { method: 'DELETE' }); histLast = 0; loadHistory(); } });

// ---- notifications (desktop app only) ----
const NF_LEVELS = [['off', 'Off'], ['toast', 'Notification'], ['sound', 'Notification and sound']];
function renderNotify(s) {
  const box = $('notify');
  box.hidden = !(hostNative && s.notify);
  if (box.hidden) return;
  const n = s.notify;
  for (const k of ['joins', 'offers', 'received']) {
    const sel = $(`nf-${k}`);
    if (!sel.options.length) sel.replaceChildren(...NF_LEVELS.map(([v, t]) => h('option', { value: v }, t)));
    if (document.activeElement !== sel) sel.value = n[k];
  }
  $('nf-quiet').checked = n.quietPresenting;
  $('nf-presenting').textContent = n.presenting ? '(quiet right now)' : '';
  $('nf-unmute').hidden = !n.muteUntil;
  const until = n.muteUntil && n.muteUntil < 4e12 ? `Muted until ${new Date(n.muteUntil).toLocaleTimeString([], { timeStyle: 'short' })}` : n.muteUntil ? 'Muted until you turn it on' : '';
  $('nf-state').textContent = until || (n.presenting ? 'quiet while you present' : [n.joins, n.offers, n.received].every((v) => v === 'off') ? 'all off' : 'on');
}
const nfSave = (body) => api('host/notify', { method: 'POST', body: JSON.stringify(body) }).catch(() => null);
for (const k of ['joins', 'offers', 'received']) $(`nf-${k}`).addEventListener('change', (e) => nfSave({ [k]: e.target.value }));
$('nf-quiet').addEventListener('change', (e) => nfSave({ quietPresenting: e.target.checked }));
for (const b of document.querySelectorAll('[data-mute]')) b.addEventListener('click', () => nfSave({ muteMinutes: Number(b.dataset.mute) }));
$('nf-unmute').addEventListener('click', () => nfSave({ muteMinutes: 0 }));
$('nf-test').addEventListener('click', async () => {
  const r = await api('host/notify/test', { method: 'POST' }).then((x) => x.json()).catch(() => null);
  if (!r) return toast('Could not send a test.');
  if (!r.shown) toast('Nothing shown: notifications are off, muted or quiet right now.');
});

function renderWatch(nb) {
  const box = $('nb-watch');
  box.hidden = !state.me.host;
  if (box.hidden) return;
  const sel = $('w-peer');
  const want = nb.watch ? nb.watch.peer : sel.value;
  if (document.activeElement !== sel) {
    const opts = nb.peers.map((p) => h('option', { value: p.id }, p.name));
    if (nb.watch && !nb.peers.some((p) => p.id === nb.watch.peer)) opts.unshift(h('option', { value: nb.watch.peer }, `${nb.watch.name} (away)`));
    if (!opts.length) opts.push(h('option', { value: '' }, 'No device nearby'));
    sel.replaceChildren(...opts);
    sel.value = want;
    if (!sel.value && sel.options.length && sel.options[0].value) sel.selectedIndex = 0;
  }
  $('w-dir').textContent = nb.watch ? `\u2192 ${nb.watch.dir}` : '';
  $('w-dir').title = nb.watch ? nb.watch.dir : '';
  $('w-off').hidden = !nb.watch;
  $('w-pick').textContent = nb.watch ? 'Change folder' : 'Choose folder';
}
$('w-pick').addEventListener('click', async () => {
  const peer = $('w-peer').value;
  if (!peer) return toast('Pick a nearby device first.');
  let r = await api('host/watch', { method: 'POST', body: JSON.stringify({ pick: true, peer }) }).catch(() => null);
  if (r && r.status === 501) {
    const dir = window.prompt('Folder to watch (full path):');
    if (!dir) return;
    r = await api('host/watch', { method: 'POST', body: JSON.stringify({ dir, peer }) }).catch(() => null);
  }
  if (r && r.status === 400) toast('That folder cannot be used. It must exist and not be the folder you receive files in.');
  else if (r && r.ok) toast('New files in that folder will be sent to the device on their own.');
});
$('w-peer').addEventListener('change', () => { if (state.nearby && state.nearby.watch) api('host/watch', { method: 'POST', body: JSON.stringify({ peer: $('w-peer').value }) }).catch(() => {}); });
$('w-off').addEventListener('click', () => api('host/watch', { method: 'POST', body: JSON.stringify({ off: true }) }).catch(() => {}));

function renderNearby(s) {
  $('history').hidden = !s.me.host;
  if (s.me.host) loadHistory();
  const host = s.me.host;
  const sec = $('nearby');
  sec.hidden = !s.nearby;
  if (sec.hidden) return;
  const nb = s.nearby;
  for (const el of sec.querySelectorAll('.switch, .pinbox, .shareline')) el.hidden = !host;
  $('nb-share').checked = !!nb.share;
  $('nb-toggle').checked = nb.on;
  peers = nb.peers;
  renderWatch(nb);
  const tr = $('nb-trust');
  tr.hidden = !state.me.host || !nb.code;
  $('nb-code').textContent = nb.code || '';
  const tl = $('nb-trusted');
  tl.replaceChildren(...(nb.trusted.length ? [document.createTextNode('Trusted: ')] : []), ...nb.trusted.flatMap((t, i) => [
    ...(i ? [document.createTextNode(', ')] : []),
    document.createTextNode(`${t.name} (${t.code}) `),
    h('button', { class: 'trusted__x', type: 'button', 'aria-label': `Stop trusting ${t.name}`, title: 'Stop trusting', onclick: () => api('host/trust/forget', { method: 'POST', body: JSON.stringify({ pk: t.pk }) }).catch(() => {}) }, '\u00d7'),
  ]));
  if (host && document.activeElement !== $('nb-pin')) $('nb-pin').value = nb.pin || '';
  const latest = new Map();
  for (const sd of nb.sends) if (!latest.has(sd.peer)) latest.set(sd.peer, sd);

  const seen = new Set();
  for (const p of peers) {
    seen.add(p.id);
    let li = peerEls.get(p.id);
    if (!li) { li = buildPeer(p); peerEls.set(p.id, li); $('nb-list').append(li); }
    updatePeer(li, p, latest.get(p.id));
  }
  for (const [id, li] of peerEls) {
    if (seen.has(id)) continue;
    peerEls.delete(id);
    li.classList.add('peer--out');
    setTimeout(() => li.remove(), 220);
  }
  renderMulti();
  $('nb-list').hidden = !peers.length;
  const radar = $('nb-radar');
  radar.hidden = !!peers.length || !nb.on;
  radar.classList.toggle('is-off', !nb.on);
  $('nb-count').hidden = !peers.length;
  $('nb-count').textContent = String(peers.length).padStart(2, '0');
  sec.classList.toggle('is-off', !nb.on);
  if (!nb.on) {
    radar.hidden = false;
    radar.querySelector('b').textContent = 'You are hidden from nearby devices.';
    radar.querySelector('.radar__txt span').textContent = 'Switch visibility back on to see and receive from other devices on this Wi-Fi.';
  } else {
    radar.querySelector('b').textContent = 'Looking for devices on this network…';
    radar.querySelector('.radar__txt span').textContent = 'Open SendIt or LocalSend on another device on the same Wi-Fi and it shows up here.';
  }
}
$('nb-pin').addEventListener('change', async (e) => {
  const r = await api('host/pin', { method: 'POST', body: JSON.stringify({ pin: e.target.value.trim() }) }).catch(() => null);
  if (!r || !r.ok) toast('A PIN can only use letters and digits.');
  else toast(e.target.value.trim() ? 'PIN saved. Senders must type it.' : 'PIN removed.');
});
$('nb-share').addEventListener('change', (e) => api('host/share-nearby', { method: 'POST', body: JSON.stringify({ on: e.target.checked }) }).then(() => toast(e.target.checked ? 'Approved devices on your link can now send to nearby devices through this PC.' : 'Approved devices can no longer see nearby devices.')));
$('nb-toggle').addEventListener('change', (e) => api('host/nearby', { method: 'POST', body: JSON.stringify({ on: e.target.checked }) }));

function renderOffers(s) {
  const box = $('offers');
  const list = s.me.host && s.nearby ? s.nearby.offers : [];
  const seen = new Set();
  for (const o of list) {
    seen.add(o.id);
    let el = offerEls.get(o.id);
    if (!el) {
      const left = Math.max(1000, o.expiresAt - Date.now());
      const more = o.count - o.names.length;
      el = h('div', { class: 'slip slip--offer', role: 'group', 'aria-label': 'Incoming files' },
        h('span', { class: 'peer__icon peer__icon--lg' }, icon(peerIcon(o.type))),
        h('div', { class: 'slip__txt' },
          h('b', null, o.from), ` wants to send you ${o.count} file${o.count === 1 ? '' : 's'} · ${bytesLabel(o.bytes)}`,
          h('span', { class: 'slip__files typed' }, o.names.join('   '), more > 0 ? `   +${more} more` : '')),
        h('div', { class: 'slip__btns' },
          h('button', { class: 'btn btn--primary', type: 'button', onclick: () => api(`host/offers/${o.id}/accept`, { method: 'POST' }) }, icon('check'), 'Accept'),
          h('button', { class: 'btn', type: 'button', onclick: () => api(`host/offers/${o.id}/decline`, { method: 'POST' }) }, 'Decline')),
        h('i', { class: 'slip__timer', 'aria-hidden': 'true' }));
      el.querySelector('.slip__timer').style.setProperty('--left', `${left}ms`);
      offerEls.set(o.id, el);
      box.append(el);
    }
  }
  for (const [id, el] of offerEls) {
    if (seen.has(id)) continue;
    offerEls.delete(id);
    el.classList.add('slip--out');
    setTimeout(() => el.remove(), 200);
  }
}

// Send browser-side files (picked or dropped in a plain browser) to a nearby device, relayed by the local server.
const pendingFiles = new Map();
async function sendFilesToPeer(id, files, pin) {
  const peer = peers.find((p) => p.id === id);
  if (!peer || !files.length) return;
  const label = files.length === 1 ? files[0].rel || files[0].file.name : `${files.length} files`;
  const meta = files.map((f, i) => ({ id: `f${i}`, name: f.rel || f.file.name, size: f.file.size, type: f.file.type || '' }));
  const r = await api(`${nbp()}peers/${id}/offer`, { method: 'POST', body: JSON.stringify({ label, files: meta, pin }) }).catch(() => null);
  if (!r || !r.ok) {
    const e = r ? await r.json().catch(() => ({})) : {};
    if (e.error === 'pin-required') { pendingFiles.set(id, files); return; }
    if (e.error !== 'declined') toast(e.error === 'peer-gone' ? `${peer.name} is no longer on the network.` : e.error === 'busy' ? `${peer.name} is busy.` : `Could not reach ${peer.name}.`);
    return;
  }
  const { sendId } = await r.json();
  for (let i = 0; i < files.length; i++) {
    const u = await fetch(`${base}api/${nbp()}peers/${id}/upload/${sendId}/f${i}`, { method: 'PUT', credentials: 'same-origin', headers: { 'x-sendit': '1' }, body: files[i].file }).catch(() => null);
    if (!u || !u.ok) { toast(`Sending to ${peer.name} stopped.`); return; }
  }
}

async function dropOnPeer(id, dt) {
  const entries = [...(dt.items || [])].map((i) => (i.kind === 'file' && i.webkitGetAsEntry ? i.webkitGetAsEntry() : null)).filter(Boolean);
  const files = [];
  if (!entries.length) for (const f of dt.files) files.push({ file: f, rel: '' });
  for (const e of entries) {
    const out = [];
    try { await walkEntry(e, out, ''); } catch { continue; }
    for (const o of out) files.push(e.isDirectory ? o : { file: o.file, rel: '' });
  }
  sendFilesToPeer(id, files);
}

// ---- several devices at once (host only) ----
function renderMulti() {
  for (const id of [...picked]) if (!peerEls.has(id)) picked.delete(id);
  const box = $('nb-multi');
  box.hidden = !(state && state.me.host) || picked.size < 1;
  $('multi-n').textContent = picked.size === 1 ? '1 device selected' : `${picked.size} devices selected`;
}
async function multiSend(kind) {
  const ids = [...picked];
  if (!ids.length) return;
  if (hostNative) {
    const r = await api('host/send-many', { method: 'POST', body: JSON.stringify({ peers: ids, kind }) }).catch(() => null);
    if (r && r.ok) { const v = await r.json().catch(() => ({})); if (v.devices > 1) toast(`Offering ${v.count === 1 ? 'the file' : `${v.count} files`} to ${v.devices} devices.`); }
    else if (r && r.status === 404) toast('Those devices are no longer nearby.');
    else if (r) toast('Could not send. Are the devices still on the network?');
    return;
  }
  const input = $(kind === 'folder' ? 'peer-folder-input' : 'peer-file-input');
  input.dataset.peer = '*';
  input.click();
}
$('multi-files').addEventListener('click', () => multiSend('files'));
$('multi-folder').addEventListener('click', () => multiSend('folder'));
$('multi-clear').addEventListener('click', () => {
  picked.clear();
  for (const li of peerEls.values()) { li.classList.remove('is-picked'); li.querySelector('.peer__pick input').checked = false; }
  renderMulti();
});

async function pickForPeer(id, kind) {
  if (hostNative) {
    const r = await api(`host/peers/${id}/pick`, { method: 'POST', body: JSON.stringify({ kind }) }).catch(() => null);
    if (r && !r.ok) toast('Could not send. Is the device still on the network?');
    return;
  }
  const input = $(kind === 'folder' ? 'peer-folder-input' : 'peer-file-input');
  input.dataset.peer = id;
  input.click();
}
const targetsOf = (id) => (id === '*' ? [...picked] : [id]);
$('peer-file-input').addEventListener('change', (e) => { const items = [...e.target.files].map((f) => ({ file: f, rel: '' })); for (const id of targetsOf(e.target.dataset.peer)) sendFilesToPeer(id, items); e.target.value = ''; });
$('peer-folder-input').addEventListener('change', (e) => { const items = [...e.target.files].map((f) => ({ file: f, rel: f.webkitRelativePath || f.name })); for (const id of targetsOf(e.target.dataset.peer)) sendFilesToPeer(id, items); e.target.value = ''; });

// ---- updates (from GitHub Releases; the app checks on its own and the host decides) ----
const UP_ERR = {
  offline: 'Could not reach GitHub.', 'github-error': 'GitHub did not answer. Try again later.', 'no-release': 'No release found yet.', 'bad-response': 'GitHub sent something unexpected.',
  'checksum-mismatch': 'The download did not match its checksum, so it was not installed.', 'no-checksum': 'This release has no checksum file, so SendIt will not install it. Download it from the release page.',
  'no-signature': 'This release is not signed, so SendIt will not install it. Download it from the release page.', 'bad-signature': 'The download is not signed by the SendIt author, so it was not installed.',
  'download-failed': 'The download failed. Try again.', disk: 'Could not write the download to disk.', 'too-big': 'The download is larger than expected, so it was stopped.', spawn: 'Could not start the installer step.',
};
let upDismissed = sessionStorage.getItem('sendit-up-later') || '';
function renderUpdate(s) {
  const el = $('update');
  const u = s.me.host && s.update;
  $('ver').textContent = u ? u.current : '';
  $('up-check').hidden = !u;
  const sh = s.me.host && s.shell;
  $('shell-toggle').hidden = !(sh && sh.can);
  if (sh && sh.can) $('shell-toggle').textContent = sh.on ? 'Remove from right-click menu' : 'Add to right-click menu';
  if (!u) { el.hidden = true; return; }
  const live = ['available', 'downloading', 'ready', 'error'].includes(u.state) && u.latest;
  el.hidden = !live || (u.state === 'available' && (upDismissed === u.latest || u.skipped));
  if (el.hidden) return;
  const pct = u.size ? Math.min(1, u.done / u.size) : 0;
  const go = $('up-go');
  $('up-bar').hidden = u.state !== 'downloading';
  $('up-bar').querySelector('i').style.setProperty('--p', pct);
  $('up-notes').hidden = !u.page;
  $('up-later').hidden = u.state !== 'available';
  $('up-skip').hidden = u.state !== 'available';
  if (u.state !== 'available') $('up-changes').hidden = true;
  go.disabled = u.state === 'downloading' || u.state === 'ready';
  if (u.state === 'downloading') {
    $('up-title').textContent = `Downloading SendIt ${u.latest}`;
    $('up-sub').textContent = `${Math.round(pct * 100)}%  ·  ${fmtSize(u.done)} of ${fmtSize(u.size)}`;
    go.textContent = 'Downloading…';
  } else if (u.state === 'ready') {
    $('up-title').textContent = u.restarting ? 'Restarting into the new version…' : 'Downloaded and checked';
    $('up-sub').textContent = u.restarting ? 'SendIt closes for a moment and comes back by itself.' : 'Open the downloaded disk image and drag SendIt to Applications.';
    go.textContent = 'Installing…';
  } else if (u.state === 'error') {
    $('up-title').textContent = 'The update did not finish';
    $('up-sub').textContent = UP_ERR[u.error] || 'Something went wrong.';
    go.textContent = 'Try again';
  } else {
    $('up-title').textContent = `SendIt ${u.latest} is out`;
    $('up-sub').textContent = `You have ${u.current}.${u.canInstall ? '' : ' Download it from the release page.'}`;
    go.textContent = u.canInstall ? 'Update now' : 'Get it';
  }
  go.onclick = () => {
    if (u.canInstall && !(u.state === 'error' && !u.latest)) api('host/update/install', { method: 'POST' }).then(async (r) => { if (!r.ok) toast(UP_ERR[(await r.json().catch(() => ({}))).error] || 'Could not start the update. Open the release page instead.'); });
    else openExternal(u.page);
  };
  const notes = (u.notes || '').replace(/\*\*|`/g, '').replace(/^\s*[-*] /gm, '• ').trim();
  $('up-notes').textContent = notes ? 'What changed' : 'Release page';
  $('up-notes').onclick = () => {
    const box = $('up-changes');
    if (!notes) return openExternal(u.page);
    box.textContent = notes;
    box.hidden = !box.hidden;
    $('up-notes').textContent = box.hidden ? 'What changed' : 'Hide changes';
  };
  $('up-skip').onclick = () => api('host/update/skip', { method: 'POST' }).then(() => { el.hidden = true; toast(`Skipped ${u.latest}. Check for updates brings it back.`); });
  $('up-later').onclick = () => { upDismissed = u.latest; sessionStorage.setItem('sendit-up-later', u.latest); el.hidden = true; };
}
function openExternal(url) {
  if (hostNative) api('host/open-url', { method: 'POST', body: JSON.stringify({ url }) });
  else window.open(url, '_blank', 'noopener');
}
$('shell-toggle').addEventListener('click', async () => {
  const on = state && state.shell && !state.shell.on;
  const r = await api('host/context-menu', { method: 'POST', body: JSON.stringify({ on }) }).catch(() => null);
  toast(r && r.ok ? (on ? 'Added. Right-click a file or folder in Explorer, then Send with SendIt.' : 'Removed from the right-click menu.') : 'Could not change the right-click menu.');
});
$('up-check').addEventListener('click', async () => {
  const b = $('up-check');
  b.disabled = true; b.textContent = 'Checking…';
  const r = await api('host/update/check', { method: 'POST' }).catch(() => null);
  b.disabled = false; b.textContent = 'Check for updates';
  if (!r || !r.ok) return toast('Could not check for updates.');
  const u = await r.json();
  if (u.state === 'none') toast(`You have the latest version (${u.current}).`);
  else if (u.state === 'error') toast(UP_ERR[u.error] || 'Could not check for updates.');
  else if (u.state === 'available') { upDismissed = ''; sessionStorage.removeItem('sendit-up-later'); }
});

// ---- desktop shell hooks (the Tauri window calls these; a plain browser never does) ----
const cssPoint = (x, y) => [x / (window.devicePixelRatio || 1), y / (window.devicePixelRatio || 1)];
window.__sendit = {
  drag(on, x, y) {
    if (!on) { drop.classList.remove('is-over'); hoverPeer(null); return; }
    const card = x == null ? null : peerCardAt(...cssPoint(x, y));
    hoverPeer(card);
    drop.classList.toggle('is-over', !card);
    if (!card) showTab('send');
  },
  async dropPaths(paths, x, y) {
    drop.classList.remove('is-over');
    const card = peerCardAt(...cssPoint(x, y));
    hoverPeer(null);
    if (card) {
      const r = await api(`host/peers/${card.dataset.id}/send-paths`, { method: 'POST', body: JSON.stringify({ paths }) }).catch(() => null);
      if (!r || !r.ok) toast('Could not send. Is the device still on the network?');
      return;
    }
    const r = await api('host/add-paths', { method: 'POST', body: JSON.stringify({ paths }) }).catch(() => null);
    const n = r && r.ok ? (await r.json()).added : 0;
    toast(n ? `Ready for the other laptop: ${n} file${n === 1 ? '' : 's'}` : 'Could not read what you dropped.');
  },
};

// ---- links to GitHub: in the desktop window, open in the real browser ----
document.addEventListener('click', (e) => {
  const a = e.target.closest && e.target.closest('a[data-ext]');
  if (!a || !hostNative) return;
  e.preventDefault();
  api('host/open-url', { method: 'POST', body: JSON.stringify({ url: a.href }) });
});

// ---- appearance: two themes, each light or dark -----------------------------

const T = window.SenditTheme;
const THEME_NAMES = { waybill: 'Waybill', plain: 'Plain' };
const MODE_LABEL = { system: 'System', light: 'Light', dark: 'Dark' };

function buildAppearance() {
  document.querySelectorAll('.appearance').forEach((box) => {
    const seg = h('div', { class: 'themes', role: 'radiogroup', 'aria-label': 'Theme' },
      h('i', { class: 'themes__pill', 'aria-hidden': 'true' }),
      ...T.themes.map((id) => h('button', { class: 'theme', type: 'button', role: 'radio', 'aria-checked': 'false', 'data-theme': id, onclick: () => T.setTheme(id) },
        h('span', { class: `sw sw--${id}`, 'aria-hidden': 'true' }), h('span', null, THEME_NAMES[id]))));
    const mode = h('button', { class: 'modebtn', type: 'button', onclick: () => T.cycleMode() },
      h('span', { class: 'modebtn__icons', 'aria-hidden': 'true' }, icon('auto'), icon('sun'), icon('moon')));
    box.replaceChildren(seg, mode);
    seg.addEventListener('keydown', (e) => {
      if (!['ArrowLeft', 'ArrowRight'].includes(e.key)) return;
      const i = T.themes.indexOf(T.theme());
      const n = T.themes[(i + (e.key === 'ArrowRight' ? 1 : T.themes.length - 1)) % T.themes.length];
      T.setTheme(n);
      seg.querySelector(`[data-theme="${n}"]`).focus();
    });
  });
}
function syncAppearance() {
  const t = T.theme();
  const idx = T.themes.indexOf(t);
  document.querySelectorAll('.themes').forEach((seg) => {
    seg.style.setProperty('--i', idx);
    seg.querySelectorAll('.theme').forEach((b) => b.setAttribute('aria-checked', String(b.dataset.theme === t)));
  });
  const pref = T.mode();
  document.querySelectorAll('.modebtn').forEach((b) => {
    b.dataset.pref = pref;
    const label = `Colour mode: ${MODE_LABEL[pref]}${pref === 'system' ? ` (${T.resolved()})` : ''}. Click to change.`;
    b.setAttribute('aria-label', label);
    b.title = label;
  });
}
buildAppearance();
syncAppearance();
document.addEventListener('sendit-appearance', syncAppearance);
