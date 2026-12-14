// Push notifications through Bark (https://bark.day.app), an iOS app that shows pushes sent to its own server.
// The iPhone app can't get pushes of its own (that needs a paid Apple team), so the relay sends Bark one when a
// session needs the person while the app is not in front; tapping it opens the session in SplitGrid through `url`.
// The device key (and the optional encryption key) are set from the iPhone app and kept per user in DATA_DIR.
import { createCipheriv, randomBytes } from 'node:crypto';
import { mkdirSync, readFileSync, renameSync, writeFileSync } from 'node:fs';
import { dirname } from 'node:path';
import type { AlertText } from './alerts';

/** Only Bark's own server: a server URL taken from a user would let the relay be pointed at any host. */
export const BARK_SERVER = 'https://api.day.app';
const KEY_RE = /^[A-Za-z0-9]{8,64}$/;
/** Bark's AES-256 key: 32 printable ASCII characters, the same as typed into Bark's encryption settings. */
const ENC_KEY_RE = /^[\x21-\x7e]{32}$/;

export interface BarkConfig {
  key: string;
  /** Set: everything but the key, the link and the thread is sent as AES-256-CBC ciphertext. */
  encryptionKey?: string;
}

/** What the iPhone app is told about the saved setting: never the keys themselves. */
export interface BarkInfo {
  keyHint: string;
  encrypted: boolean;
}

export const barkInfo = (c: BarkConfig | undefined): BarkInfo | null =>
  c ? { keyHint: `…${c.key.slice(-4)}`, encrypted: !!c.encryptionKey } : null;

/** The device key out of what was pasted: the key itself, or a Bark URL such as https://api.day.app/KEY/body. */
export function parseBarkKey(input: string): string | null {
  const s = input.trim();
  if (KEY_RE.test(s)) return s;
  let u: URL;
  try {
    u = new URL(s);
  } catch {
    return null;
  }
  if (u.origin !== BARK_SERVER) return null;
  const first = u.pathname.split('/').find(Boolean) ?? '';
  return KEY_RE.test(first) ? first : null;
}

/** Checks a `PUT /api/push` body; the error is shown in the app as is. */
export function parseBarkConfig(body: unknown): { ok: true; config: BarkConfig } | { ok: false; error: string } {
  const b = (typeof body === 'object' && body !== null ? body : {}) as Record<string, unknown>;
  const key = typeof b.key === 'string' ? parseBarkKey(b.key) : null;
  if (!key) return { ok: false, error: 'Paste the key or the push URL Bark shows (https://api.day.app/…).' };
  const enc = typeof b.encryptionKey === 'string' ? b.encryptionKey.trim() : '';
  if (enc && !ENC_KEY_RE.test(enc)) return { ok: false, error: 'The encryption key must be 32 characters (AES-256 in Bark).' };
  return { ok: true, config: enc ? { key, encryptionKey: enc } : { key } };
}

/** The JSON body of `POST /push`. With an encryption key the content goes as `ciphertext` (Bark's AES-256-CBC). */
export function barkRequest(c: BarkConfig, t: AlertText, iconUrl: string | null, iv: string = randomIv()): Record<string, string> {
  const content: Record<string, string> = { title: t.title, body: t.body, group: t.subtitle || 'SplitGrid', level: t.urgent ? 'timeSensitive' : 'active' };
  if (t.subtitle) content.subtitle = t.subtitle;
  if (iconUrl) content.icon = iconUrl;
  // The link and the thread also travel in the clear (they hold only ids): Bark's server reads `id`, and the
  // link must open even if an app version reads it only there.
  const always = { device_key: c.key, url: t.url, id: t.thread };
  if (!c.encryptionKey) return { ...always, ...content };
  const cipher = createCipheriv('aes-256-cbc', Buffer.from(c.encryptionKey, 'utf8'), Buffer.from(iv, 'utf8'));
  const plain = JSON.stringify({ ...content, url: t.url, id: t.thread });
  const ciphertext = Buffer.concat([cipher.update(plain, 'utf8'), cipher.final()]).toString('base64');
  return { ...always, ciphertext, iv };
}

/** Bark takes the IV as the 16 characters it was made of. */
function randomIv(): string {
  const abc = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789';
  return [...randomBytes(16)].map((b) => abc[b % abc.length]).join('');
}

/** Bark settings by user id, in one JSON file (none: kept in memory only). */
export class PushStore {
  private readonly users = new Map<string, BarkConfig>();

  constructor(
    private readonly file: string | null,
    private readonly log: (msg: string) => void = () => {},
  ) {
    if (!file) return;
    try {
      const data = JSON.parse(readFileSync(file, 'utf8')) as { users?: Record<string, unknown> };
      for (const [id, c] of Object.entries(data.users ?? {})) {
        const r = parseBarkConfig(c);
        if (r.ok) this.users.set(id, r.config);
      }
    } catch (e) {
      if ((e as NodeJS.ErrnoException).code !== 'ENOENT') this.log(`push settings unreadable: ${(e as Error).message}`);
    }
  }

  get(userId: string): BarkConfig | undefined {
    return this.users.get(userId);
  }

  set(userId: string, c: BarkConfig | null) {
    if (c) this.users.set(userId, c);
    else this.users.delete(userId);
    if (!this.file) return;
    mkdirSync(dirname(this.file), { recursive: true });
    const tmp = `${this.file}.tmp`;
    writeFileSync(tmp, JSON.stringify({ users: Object.fromEntries(this.users) }), { mode: 0o600 });
    renameSync(tmp, this.file);
  }
}

export interface PusherOptions {
  fetch?: typeof fetch;
  now?: () => number;
  log?: (msg: string) => void;
  /** Absolute URL of the icon Bark shows instead of its own. */
  iconUrl?: string | null;
  timeoutMs?: number;
  /** Pushes per user, so a session flapping between states can't flood the phone. */
  rateLimit?: { count: number; windowMs: number };
}

export type PushResult = { ok: true } | { ok: false; error: string };

export class Pusher {
  private readonly fetch: typeof fetch;
  private readonly now: () => number;
  private readonly log: (msg: string) => void;
  private readonly iconUrl: string | null;
  private readonly timeoutMs: number;
  private readonly rate: { count: number; windowMs: number };
  private readonly sent = new Map<string, number[]>();

  constructor(
    readonly store: PushStore,
    opts: PusherOptions = {},
  ) {
    this.fetch = opts.fetch ?? fetch;
    this.now = opts.now ?? Date.now;
    this.log = opts.log ?? (() => {});
    this.iconUrl = opts.iconUrl ?? null;
    this.timeoutMs = opts.timeoutMs ?? 10_000;
    this.rate = opts.rateLimit ?? { count: 30, windowMs: 60_000 };
  }

  /** An alert from the relay: sent if the user set Bark up and is within the rate. Never throws. */
  notify(userId: string, t: AlertText): Promise<PushResult> {
    const c = this.store.get(userId);
    if (!c) return Promise.resolve({ ok: false, error: 'not set up' });
    const now = this.now();
    const times = (this.sent.get(userId) ?? []).filter((x) => now - x < this.rate.windowMs);
    if (times.length >= this.rate.count) {
      this.sent.set(userId, times);
      return Promise.resolve({ ok: false, error: 'rate limited' });
    }
    times.push(now);
    this.sent.set(userId, times);
    return this.send(c, t);
  }

  /** One push, whatever the rate (the app's "Send a test"). */
  async send(c: BarkConfig, t: AlertText): Promise<PushResult> {
    try {
      const res = await this.fetch(`${BARK_SERVER}/push`, {
        method: 'POST',
        headers: { 'content-type': 'application/json; charset=utf-8' },
        body: JSON.stringify(barkRequest(c, t, this.iconUrl)),
        signal: AbortSignal.timeout(this.timeoutMs),
      });
      const answer = (await res.json().catch(() => null)) as { code?: number; message?: string } | null;
      if (res.ok && (answer?.code === undefined || answer.code === 200)) return { ok: true };
      const why = answer?.message ? String(answer.message).slice(0, 200) : `HTTP ${res.status}`;
      this.log(`bark refused a push: ${why}`);
      return { ok: false, error: `Bark refused the push: ${why}` };
    } catch (e) {
      const why = (e as Error).name === 'TimeoutError' ? 'no answer' : (e as Error).message;
      this.log(`bark push failed: ${why}`);
      return { ok: false, error: `Couldn't reach Bark: ${why}` };
    }
  }
}
