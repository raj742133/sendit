// Signs a release file so installed copies of SendIt can tell it came from the owner of the key,
// even if the GitHub account were ever compromised. The private key never goes in the repo.
//   node scripts/sign-release.mjs keygen                 make the key (once) and print the public key
//   node scripts/sign-release.mjs sign <file> <version>  write <file>.sig next to the file
// The signed message is "sendit-update-v1\n<version>\n<file name>\n<sha256 of the file>", so a
// valid signature cannot be reused for another version or another file.
import crypto from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';

const dir = process.env.SENDIT_KEY_DIR || path.join(os.homedir(), '.sendit-release');
const keyFile = path.join(dir, 'ed25519.pem');
const rawPublic = (key) => crypto.createPublicKey(key).export({ format: 'der', type: 'spki' }).subarray(-32).toString('hex');

const [cmd, file, version] = process.argv.slice(2);
if (cmd === 'keygen') {
  if (fs.existsSync(keyFile)) {
    console.log('key already exists, public key:', rawPublic(fs.readFileSync(keyFile)));
  } else {
    fs.mkdirSync(dir, { recursive: true });
    const { privateKey } = crypto.generateKeyPairSync('ed25519');
    fs.writeFileSync(keyFile, privateKey.export({ format: 'pem', type: 'pkcs8' }), { mode: 0o600 });
    console.log('created', keyFile, '\npublic key:', rawPublic(privateKey));
  }
} else if (cmd === 'sign' && file && version) {
  const key = crypto.createPrivateKey(fs.readFileSync(keyFile));
  const sha = crypto.createHash('sha256').update(fs.readFileSync(file)).digest('hex');
  const msg = Buffer.from(`sendit-update-v1\n${version}\n${path.basename(file)}\n${sha}`);
  fs.writeFileSync(file + '.sig', crypto.sign(null, msg, key).toString('hex') + '\n');
  console.log('signed', path.basename(file), version, '->', file + '.sig');
} else {
  console.error('usage: sign-release.mjs keygen | sign <file> <version>');
  process.exit(2);
}
