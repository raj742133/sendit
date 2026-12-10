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
  if (host && !prev) { loadLinks().then(() => { if (document.documentElement.dataset.theme === 'gate' && $('qrpanel').hidden) $('lb-qr').click(); }); }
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

function sendOne(f, job) {
  running++;
  f.state = 'sending';
  const q = new URLSearchParams({ name: f.file.name, rel: f.rel, batch: job.batch });
  const x = new XMLHttpRequest();
  f.xhr = x;
  x.open('PUT', `${base}api/upload?${q}`);
  x.setRequestHeader('x-sendit', '1');
  x.upload.onprogress = (e) => { f.loaded = e.loaded; throttleJobs(); };
  const finish = (ok) => {
    running--;
    f.state = ok ? 'done' : f.state === 'cancelled' ? 'cancelled' : 'error';
    if (ok) f.loaded = f.file.size;
    if (f.state === 'error') job.failed++;
    renderJobs();
    afterFile(job);
    pump();
  };
  x.onload = () => finish(x.status === 201);
  x.onerror = () => finish(false);
  x.onabort = () => finish(false);
  x.send(f.file);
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
    st.textContent = errN ? 'Failed' : finished ? 'Sent' : 'Sending';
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
window.addEventListener('dragover', (e) => { if (hasFiles(e)) e.preventDefault(); });
window.addEventListener('dragleave', (e) => { if (!hasFiles(e)) return; dragDepth = Math.max(0, dragDepth - 1); if (!dragDepth) drop.classList.remove('is-over'); });
window.addEventListener('drop', (e) => {
  if (!hasFiles(e)) return;
  e.preventDefault();
  dragDepth = 0;
  drop.classList.remove('is-over');
  if (!state || state.me.status !== 'approved') return;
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

// ---- desktop shell hooks (the Tauri window calls these; a plain browser never does) ----
window.__sendit = {
  drag(on) { drop.classList.toggle('is-over', !!on); if (on) showTab('send'); },
  dropped(n) { drop.classList.remove('is-over'); toast(n ? `Ready for the other laptop: ${n} file${n === 1 ? '' : 's'}` : 'Could not read what you dropped.'); },
};

// ---- themes ----------------------------------------------------------------

const THEMES = [
  { id: 'waybill', name: 'Waybill', color: '#2a3099' },
  { id: 'carbon', name: 'Carbon', color: '#161a47' },
  { id: 'gate', name: 'Gate board', color: '#0f1013' },
  { id: 'plain', name: 'Plain', color: '#f6f7f9' },
];
function currentTheme() {
  const saved = localStorage.getItem('sendit-theme');
  if (THEMES.some((t) => t.id === saved)) return saved;
  return matchMedia('(prefers-color-scheme: dark)').matches ? 'carbon' : 'waybill';
}
function applyTheme(id, persist) {
  document.documentElement.dataset.theme = id;
  if (persist) localStorage.setItem('sendit-theme', id);
  const t = THEMES.find((x) => x.id === id);
  $('meta-theme').setAttribute('content', t.color);
  document.querySelectorAll('.themes').forEach((box) => {
    box.querySelectorAll('.theme').forEach((b) => b.setAttribute('aria-checked', String(b.dataset.theme === id)));
  });
  // The gate board's link block is a boarding pass: the scannable block is always showing.
  if (id === 'gate' && state && state.me.host && $('qrpanel').hidden) $('lb-qr').click();
}
function buildThemePickers() {
  document.querySelectorAll('.themes').forEach((box) => {
    box.replaceChildren(...THEMES.map((t) => h('button', {
      class: 'theme', type: 'button', role: 'radio', 'aria-checked': 'false', 'data-theme': t.id, title: t.name,
      onclick: () => applyTheme(t.id, true),
    }, h('span', { class: `sw sw--${t.id}`, 'aria-hidden': 'true' }), h('span', null, t.name))));
    box.addEventListener('keydown', (e) => {
      if (!['ArrowLeft', 'ArrowRight'].includes(e.key)) return;
      const i = THEMES.findIndex((t) => t.id === document.documentElement.dataset.theme);
      const n = THEMES[(i + (e.key === 'ArrowRight' ? 1 : THEMES.length - 1)) % THEMES.length];
      applyTheme(n.id, true);
      box.querySelector(`[data-theme="${n.id}"]`).focus();
    });
  });
}
buildThemePickers();
applyTheme(currentTheme(), false);
