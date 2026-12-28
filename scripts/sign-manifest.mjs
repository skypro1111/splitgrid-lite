#!/usr/bin/env node
// Release manifest signing & verification tool for SplitGrid Lite auto-updates.
// Uses Node.js built-in Ed25519 (`node:crypto`) — zero npm dependencies.
//
// Commands:
//   keygen <private-pem-path>
//       Generates a new Ed25519 keypair, writes PKCS#8 PEM with mode 0600,
//       and prints the raw 32-byte base64 public key (embed in src/updater/verify.rs).
//
//   pubkey --key <pem-path>
//       Prints the raw 32-byte base64 public key for an existing private key.
//
//   sign --key <pem-path> --version <semver> --platform <plat> --file <zip> --url <https-url>
//        [--notes <text>] [--release-url <url>] [--merge <existing.json>] --out <latest.json>
//       Hashes <zip> (SHA-256), signs the canonical update payload with Ed25519,
//       merges into --merge if present, and writes <latest.json>.
//       If --key is omitted, reads SG_UPDATE_SIGNING_KEY (PEM text or file path)
//       or defaults to ~/.config/splitgrid/release-ed25519.pem.
//
//   verify --pubkey <base64> --manifest <latest.json> [--platform <plat> --file <zip>]
//       Verifies every platform signature in <latest.json> (and optional file SHA-256).

import crypto from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';

const DEFAULT_KEY_PATH = path.join(os.homedir(), '.config', 'splitgrid', 'release-ed25519.pem');
// ASN.1 SPKI prefix for Ed25519 (12 bytes) before the 32-byte raw public key.
const ED25519_SPKI_PREFIX = Buffer.from('302a300506032b6570032100', 'hex');

function signingMessage(version, platform, sha256Hex) {
  return `splitgrid-lite-update-v1\n${version}\n${platform}\n${sha256Hex.toLowerCase()}`;
}

function rawPublicKeyFromKeyObject(keyObj) {
  const pub = keyObj.type === 'private' ? crypto.createPublicKey(keyObj) : keyObj;
  const der = pub.export({ type: 'spki', format: 'der' });
  if (der.length !== 44 || !der.subarray(0, 12).equals(ED25519_SPKI_PREFIX)) {
    throw new Error('Unexpected Ed25519 SPKI public key format');
  }
  return der.subarray(12);
}

function publicKeyFromRawBase64(b64) {
  const raw = Buffer.from(b64.trim(), 'base64');
  if (raw.length !== 32) {
    throw new Error(`Expected 32-byte raw Ed25519 public key, got ${raw.length} bytes`);
  }
  const der = Buffer.concat([ED25519_SPKI_PREFIX, raw]);
  return crypto.createPublicKey({ key: der, format: 'der', type: 'spki' });
}

function loadPrivateKey(keyArg) {
  if (keyArg) {
    const pem = fs.readFileSync(keyArg, 'utf8');
    return crypto.createPrivateKey(pem);
  }
  const envVal = process.env.SG_UPDATE_SIGNING_KEY;
  if (envVal && envVal.trim()) {
    const trimmed = envVal.trim();
    const pem = trimmed.includes('BEGIN') ? trimmed : fs.readFileSync(trimmed, 'utf8');
    return crypto.createPrivateKey(pem);
  }
  if (fs.existsSync(DEFAULT_KEY_PATH)) {
    return crypto.createPrivateKey(fs.readFileSync(DEFAULT_KEY_PATH, 'utf8'));
  }
  throw new Error(`No signing key found. Pass --key, set SG_UPDATE_SIGNING_KEY, or create ${DEFAULT_KEY_PATH}`);
}

function sha256File(filePath) {
  const hash = crypto.createHash('sha256');
  const data = fs.readFileSync(filePath);
  hash.update(data);
  return { sha256: hash.digest('hex'), size: data.length };
}

function parseFlags(args) {
  const out = {};
  for (let i = 0; i < args.length; i++) {
    const arg = args[i];
    if (!arg.startsWith('--')) throw new Error(`Unexpected argument: ${arg}`);
    const key = arg.slice(2);
    const val = args[++i];
    if (val === undefined) throw new Error(`Missing value for --${key}`);
    out[key] = val;
  }
  return out;
}

function cmdKeygen(args) {
  const target = args[0] || DEFAULT_KEY_PATH;
  if (fs.existsSync(target)) {
    throw new Error(`Key file already exists at ${target} (refusing to overwrite)`);
  }
  fs.mkdirSync(path.dirname(target), { recursive: true, mode: 0o700 });
  const { publicKey, privateKey } = crypto.generateKeyPairSync('ed25519');
  const pem = privateKey.export({ type: 'pkcs8', format: 'pem' });
  fs.writeFileSync(target, pem, { mode: 0o600 });
  try {
    fs.chmodSync(target, 0o600);
  } catch {
    // Windows chmod is a no-op
  }
  const pubB64 = rawPublicKeyFromKeyObject(publicKey).toString('base64');
  console.log(`PRIVATE_KEY_PATH=${target}`);
  console.log(`PUBLIC_KEY_B64=${pubB64}`);
}

function cmdPubkey(args) {
  const flags = parseFlags(args);
  const priv = loadPrivateKey(flags.key);
  console.log(rawPublicKeyFromKeyObject(priv).toString('base64'));
}

function cmdSign(args) {
  const flags = parseFlags(args);
  for (const req of ['version', 'platform', 'file', 'url', 'out']) {
    if (!flags[req]) throw new Error(`Missing required flag --${req}`);
  }
  const version = flags.version.replace(/^v/, '');
  const platform = flags.platform;
  const priv = loadPrivateKey(flags.key);
  const { sha256, size } = sha256File(flags.file);
  const msg = signingMessage(version, platform, sha256);
  const signature = crypto.sign(null, Buffer.from(msg, 'utf8'), priv).toString('base64');

  let manifest = {
    version,
    pubDate: new Date().toISOString(),
    notes: flags.notes || '',
    releaseUrl: flags['release-url'] || `https://github.com/skypro1111/splitgrid-lite/releases/tag/v${version}`,
    platforms: {},
  };

  if (flags.merge && fs.existsSync(flags.merge)) {
    const existing = JSON.parse(fs.readFileSync(flags.merge, 'utf8'));
    if (existing.version === version && existing.platforms && typeof existing.platforms === 'object') {
      manifest.platforms = { ...existing.platforms };
      if (!flags.notes && existing.notes) manifest.notes = existing.notes;
      if (!flags['release-url'] && existing.releaseUrl) manifest.releaseUrl = existing.releaseUrl;
    }
  }

  manifest.platforms[platform] = {
    url: flags.url,
    sha256,
    signature,
    size,
  };

  fs.mkdirSync(path.dirname(path.resolve(flags.out)), { recursive: true });
  fs.writeFileSync(flags.out, JSON.stringify(manifest, null, 2) + '\n', 'utf8');
  console.log(`Signed ${platform} v${version} (${size} bytes, sha256=${sha256.slice(0, 12)}…) -> ${flags.out}`);
}

function cmdVerify(args) {
  const flags = parseFlags(args);
  if (!flags.pubkey || !flags.manifest) {
    throw new Error('Usage: verify --pubkey <b64> --manifest <latest.json> [--platform <plat> --file <zip>]');
  }
  const pubKey = publicKeyFromRawBase64(flags.pubkey);
  const manifest = JSON.parse(fs.readFileSync(flags.manifest, 'utf8'));
  const platforms = manifest.platforms || {};
  const names = Object.keys(platforms);
  if (names.length === 0) throw new Error('Manifest has no platforms');

  for (const plat of names) {
    const entry = platforms[plat];
    const msg = signingMessage(manifest.version, plat, entry.sha256);
    const sig = Buffer.from(entry.signature, 'base64');
    const ok = crypto.verify(null, Buffer.from(msg, 'utf8'), pubKey, sig);
    if (!ok) throw new Error(`Invalid Ed25519 signature for ${plat}`);
    if (flags.platform === plat && flags.file) {
      const { sha256 } = sha256File(flags.file);
      if (sha256.toLowerCase() !== entry.sha256.toLowerCase()) {
        throw new Error(`SHA-256 mismatch for ${plat}: expected ${entry.sha256}, got ${sha256}`);
      }
    }
  }
  console.log(`Verified ${names.length} platform(s) in ${flags.manifest} (v${manifest.version})`);
}

const [cmd, ...rest] = process.argv.slice(2);
try {
  if (cmd === 'keygen') cmdKeygen(rest);
  else if (cmd === 'pubkey') cmdPubkey(rest);
  else if (cmd === 'sign') cmdSign(rest);
  else if (cmd === 'verify') cmdVerify(rest);
  else {
    console.error('Usage: sign-manifest.mjs <keygen|pubkey|sign|verify> ...');
    process.exit(2);
  }
} catch (err) {
  console.error(`sign-manifest: ${err.message}`);
  process.exit(1);
}
