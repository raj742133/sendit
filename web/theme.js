// Runs before first paint (classic script in <head>) so the page never flashes the wrong theme.
// Two themes (waybill, plain) x three modes (system, light, dark).
(() => {
  const THEMES = ['waybill', 'plain'];
  const MODES = ['system', 'light', 'dark'];
  const COLOR = { waybill: { light: '#2a3099', dark: '#161a47' }, plain: { light: '#f6f7f9', dark: '#16181d' } };
  const mq = matchMedia('(prefers-color-scheme: dark)');
  const store = (k, v) => { try { v === undefined ? void 0 : localStorage.setItem(k, v); return localStorage.getItem(k); } catch { return null; } };

  // Earlier builds had four themes: carbon was waybill at night.
  let t = store('sendit-theme');
  let m = store('sendit-mode');
  if (t === 'carbon') { t = 'waybill'; m = m || 'dark'; store('sendit-theme', t); store('sendit-mode', m); }
  if (t === 'gate') { t = 'waybill'; store('sendit-theme', t); }

  const api = {
    themes: THEMES,
    modes: MODES,
    theme() { const v = store('sendit-theme'); return THEMES.includes(v) ? v : 'waybill'; },
    mode() { const v = store('sendit-mode'); return MODES.includes(v) ? v : 'system'; },
    resolved() { const m = api.mode(); return m === 'system' ? (mq.matches ? 'dark' : 'light') : m; },
    apply() {
      const root = document.documentElement;
      root.dataset.theme = api.theme();
      root.dataset.mode = api.resolved();
      root.dataset.pref = api.mode();
      const meta = document.getElementById('meta-theme');
      if (meta) meta.setAttribute('content', COLOR[api.theme()][api.resolved()]);
      document.dispatchEvent(new CustomEvent('sendit-appearance'));
    },
    setTheme(id) { if (THEMES.includes(id)) { store('sendit-theme', id); api.apply(); } },
    setMode(id) { if (MODES.includes(id)) { store('sendit-mode', id); api.apply(); } },
    cycleMode() { api.setMode(MODES[(MODES.indexOf(api.mode()) + 1) % MODES.length]); },
  };
  window.SenditTheme = api;
  mq.addEventListener('change', () => { if (api.mode() === 'system') api.apply(); });
  api.apply();
})();
