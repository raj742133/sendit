// Files a finished build under builds/<platform>/v<version>/ and refreshes builds/README.md.
// Usage: node scripts/archive-build.mjs windows dist/SendIt.exe
//        node scripts/archive-build.mjs macos path/to/SendIt.dmg
// The version comes from package.json. Older versions are never touched, so every build stays downloadable.
import fs from 'node:fs';
import path from 'node:path';
import crypto from 'node:crypto';

const PLATFORMS = { windows: { label: 'Windows', arch: 'x64' }, macos: { label: 'macOS', arch: 'universal' } };
const root = path.resolve('builds');
const sha = (f) => crypto.createHash('sha256').update(fs.readFileSync(f)).digest('hex');
const mb = (n) => (n / 1048576).toFixed(1) + ' MB';
const semver = (a, b) => a.split('.').map(Number).reduce((r, n, i) => r || n - Number(b.split('.')[i]), 0);

const [platform, file] = process.argv.slice(2);
if (platform) {
  if (!PLATFORMS[platform] || !file || !fs.existsSync(file)) { console.error('usage: archive-build.mjs <windows|macos> <built file>'); process.exit(1); }
  const version = JSON.parse(fs.readFileSync('package.json', 'utf8')).version;
  const dir = path.join(root, platform, `v${version}`);
  const ext = path.extname(file);
  const name = `SendIt-${version}-${platform}-${PLATFORMS[platform].arch}${ext}`;
  if (fs.existsSync(path.join(dir, name))) { console.error(`${name} already archived. Bump the version in package.json and src-tauri/tauri.conf.json first.`); process.exit(1); }
  fs.mkdirSync(dir, { recursive: true });
  fs.copyFileSync(file, path.join(dir, name));
  fs.writeFileSync(path.join(dir, 'SHA256SUMS.txt'), `${sha(path.join(dir, name))} *${name}\n`);
  console.log('archived', path.join(dir, name));
}

// ---- index ----
let md = '# Builds\n\nEvery build of SendIt, kept per platform and version. Older versions stay here when a new one is added.\nThe newest Windows build is also on the [Releases page](https://github.com/raj742133/sendit/releases/latest).\n\n';
for (const [key, p] of Object.entries(PLATFORMS)) {
  md += `## ${p.label}\n\n`;
  const pdir = path.join(root, key);
  const versions = fs.existsSync(pdir) ? fs.readdirSync(pdir).filter((d) => /^v\d+\.\d+\.\d+$/.test(d)).sort((a, b) => semver(b.slice(1), a.slice(1))) : [];
  if (!versions.length) { md += '_No build yet._\n\n'; continue; }
  md += '| Version | Download | Size | SHA-256 |\n|---|---|---|---|\n';
  for (const v of versions) {
    for (const f of fs.readdirSync(path.join(pdir, v)).filter((x) => x !== 'SHA256SUMS.txt')) {
      const full = path.join(pdir, v, f);
      md += `| ${v.slice(1)}${v === versions[0] ? ' (latest)' : ''} | [${f}](${key}/${v}/${encodeURIComponent(f)}) | ${mb(fs.statSync(full).size)} | \`${sha(full).slice(0, 16)}…\` |\n`;
    }
  }
  md += '\n';
}
fs.mkdirSync(root, { recursive: true });
fs.writeFileSync(path.join(root, 'README.md'), md);
console.log('updated builds/README.md');
