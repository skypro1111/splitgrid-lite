// Push notifications when a session needs the person while no app of theirs is in front. Natively through APNs
// (`apns.ts`) to the phones the app registered, when the relay has an APNs key; otherwise through Bark
// (https://bark.day.app), an iOS app that shows pushes sent to its own server, for an app build that can't get
// pushes (a free Apple team). Tapping either opens the session in SplitGrid. Bark's device key (and the optional
// encryption key) and the native device tokens are set from the iPhone app and kept per user in DATA_DIR.
import { createCipheriv, randomBytes } from 'node:crypto';
import { mkdirSync, readFileSync, renameSync, writeFileSync } from 'node:fs';
import { dirname } from 'node:path';
import type { AlertText } from './alerts';
import { TOKEN_RE, type Apns, type ApnsEnv } from './apns';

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
  const content: Record<string, string> = { title: t.title, body: t.body, group: t.group, level: t.urgent ? 'timeSensitive' : 'active' };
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

/** A phone of the user's that takes native pushes. */
export interface Device {
  token: string;
  env: ApnsEnv;
  /** When the app last sent it (ms). */
  at: number;
}

/** Most phones per user: an older token is dropped for a newer one. */
export const MAX_DEVICES = 10;

const isDevice = (d: unknown): d is Device => {
  const x = d as Device;
  return typeof x?.token === 'string' && TOKEN_RE.test(x.token) && (x.env === 'production' || x.env === 'sandbox') && typeof x.at === 'number';
};

/** What a user muted in the app: no push for these, though they still show (and count) there as usual. */
export interface Mutes {
  workspaces: { producerId: string; workspaceId: string }[];
  sessions: { producerId: string; sessionId: string }[];
}

/** Most mutes of each kind per user: the oldest goes for a new one. */
export const MAX_MUTES = 1000;
const MUTE_ID_MAX = 512;
const muteKey = (producerId: string, id: string) => `${producerId}\n${id}`;
const isMuteId = (v: unknown): v is string => typeof v === 'string' && v.length > 0 && v.length <= MUTE_ID_MAX && !v.includes('\n');

/** A user's mutes as kept: `producerId\nid` keys, oldest first. */
interface MuteSets {
  workspaces: Set<string>;
  sessions: Set<string>;
}

/**
 * Bark settings, native-push devices and mutes by user id, in one JSON file (none: kept in memory only). The file
 * is `{users: {<id>: Bark}, devices: {<id>: Device[]}, mutes: {<id>: Mutes}}`; older files lack the later keys.
 */
export class PushStore {
  private readonly users = new Map<string, BarkConfig>();
  private readonly phones = new Map<string, Device[]>();
  private readonly muted = new Map<string, MuteSets>();

  constructor(
    private readonly file: string | null,
    private readonly log: (msg: string) => void = () => {},
  ) {
    if (!file) return;
    try {
      const data = JSON.parse(readFileSync(file, 'utf8')) as { users?: Record<string, unknown>; devices?: Record<string, unknown>; mutes?: Record<string, unknown> };
      for (const [id, c] of Object.entries(data.users ?? {})) {
        const r = parseBarkConfig(c);
        if (r.ok) this.users.set(id, r.config);
      }
      for (const [id, list] of Object.entries(data.devices ?? {})) {
        const ok = Array.isArray(list) ? list.filter(isDevice).slice(-MAX_DEVICES) : [];
        if (ok.length) this.phones.set(id, ok);
      }
      for (const [id, m] of Object.entries(data.mutes ?? {})) {
        const x = m as Partial<Mutes> | null;
        const sets: MuteSets = { workspaces: new Set(), sessions: new Set() };
        for (const w of Array.isArray(x?.workspaces) ? x.workspaces : []) if (isMuteId(w?.producerId) && isMuteId(w?.workspaceId)) sets.workspaces.add(muteKey(w.producerId, w.workspaceId));
        for (const v of Array.isArray(x?.sessions) ? x.sessions : []) if (isMuteId(v?.producerId) && isMuteId(v?.sessionId)) sets.sessions.add(muteKey(v.producerId, v.sessionId));
        if (sets.workspaces.size || sets.sessions.size) this.muted.set(id, sets);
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
    this.save();
  }

  devices(userId: string): Device[] {
    return this.phones.get(userId) ?? [];
  }

  /** The app's token for this user; taken away from any other user (the phone signed in as someone else). */
  addDevice(userId: string, token: string, env: ApnsEnv, at: number) {
    this.forget(token);
    const list = [...this.devices(userId), { token, env, at }].slice(-MAX_DEVICES);
    this.phones.set(userId, list);
    this.save();
  }

  /** Removes a token from this user (the app signed out); false if it wasn't theirs. */
  removeDevice(userId: string, token: string): boolean {
    const list = this.devices(userId);
    if (!list.some((d) => d.token === token)) return false;
    this.setDevices(userId, list.filter((d) => d.token !== token));
    this.save();
    return true;
  }

  /** After a push: a dead token goes, and one that worked in the other environment keeps that one. */
  updateDevice(userId: string, token: string, change: { gone: true } | { env: ApnsEnv }) {
    const list = this.devices(userId);
    const next = 'gone' in change ? list.filter((d) => d.token !== token) : list.map((d) => (d.token === token ? { ...d, env: change.env } : d));
    if (JSON.stringify(next) === JSON.stringify(list)) return;
    this.setDevices(userId, next);
    this.save();
  }

  mutes(userId: string): Mutes {
    const m = this.muted.get(userId);
    const split = (k: string) => k.split('\n') as [string, string];
    return {
      workspaces: [...(m?.workspaces ?? [])].map(split).map(([producerId, workspaceId]) => ({ producerId, workspaceId })),
      sessions: [...(m?.sessions ?? [])].map(split).map(([producerId, sessionId]) => ({ producerId, sessionId })),
    };
  }

  /** Mutes or unmutes one workspace or session; false for ids that can't be one. */
  setMuted(userId: string, kind: 'workspace' | 'session', producerId: unknown, id: unknown, muted: boolean): boolean {
    if (!isMuteId(producerId) || !isMuteId(id)) return false;
    const m = this.muted.get(userId) ?? { workspaces: new Set<string>(), sessions: new Set<string>() };
    const set = kind === 'workspace' ? m.workspaces : m.sessions;
    const key = muteKey(producerId, id);
    set.delete(key);
    if (muted) {
      set.add(key);
      while (set.size > MAX_MUTES) set.delete(set.values().next().value!);
    }
    if (m.workspaces.size || m.sessions.size) this.muted.set(userId, m);
    else this.muted.delete(userId);
    this.save();
    return true;
  }

  /** The session, or its workspace, is muted. */
  isMuted(userId: string, producerId: string, workspaceId: string, sessionId: string): boolean {
    const m = this.muted.get(userId);
    return !!m && (m.sessions.has(muteKey(producerId, sessionId)) || m.workspaces.has(muteKey(producerId, workspaceId)));
  }

  private forget(token: string) {
    for (const [id, list] of this.phones) {
      if (list.some((d) => d.token === token)) this.setDevices(id, list.filter((d) => d.token !== token));
    }
  }

  private setDevices(userId: string, list: Device[]) {
    if (list.length) this.phones.set(userId, list);
    else this.phones.delete(userId);
  }

  private save() {
    if (!this.file) return;
    mkdirSync(dirname(this.file), { recursive: true });
    const tmp = `${this.file}.tmp`;
    const mutes = Object.fromEntries([...this.muted.keys()].map((id) => [id, this.mutes(id)]));
    const data = { users: Object.fromEntries(this.users), devices: Object.fromEntries(this.phones), ...(this.muted.size ? { mutes } : {}) };
    writeFileSync(tmp, JSON.stringify(data), { mode: 0o600 });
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
  /** Native pushes (null: APNs not configured). */
  apns?: Apns | null;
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
  readonly apns: Apns | null;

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
    this.apns = opts.apns ?? null;
  }

  /** How the user's alerts would go now: to their phones natively, through Bark, or not at all. */
  route(userId: string): 'native' | 'bark' | null {
    if (this.apns && this.store.devices(userId).length) return 'native';
    return this.store.get(userId) ? 'bark' : null;
  }

  /**
   * An alert from the relay, within the rate: to the user's phones natively if any is registered (and APNs is
   * configured), otherwise through Bark if set up; never both. Never throws.
   */
  notify(userId: string, t: AlertText): Promise<PushResult> {
    const route = this.route(userId);
    if (!route) return Promise.resolve({ ok: false, error: 'not set up' });
    const now = this.now();
    const times = (this.sent.get(userId) ?? []).filter((x) => now - x < this.rate.windowMs);
    if (times.length >= this.rate.count) {
      this.sent.set(userId, times);
      return Promise.resolve({ ok: false, error: 'rate limited' });
    }
    times.push(now);
    this.sent.set(userId, times);
    return route === 'native' ? this.sendNative(userId, t) : this.send(this.store.get(userId)!, t);
  }

  /** One push to each of the user's phones, whatever the rate; ok if any took it. Dead tokens are forgotten. */
  async sendNative(userId: string, t: AlertText): Promise<PushResult> {
    const apns = this.apns;
    const devices = this.store.devices(userId);
    if (!apns) return { ok: false, error: 'This relay has no APNs key.' };
    if (!devices.length) return { ok: false, error: 'No phone is registered for pushes.' };
    const results = await Promise.all(devices.map((d) => apns.send(d.token, d.env, t).then((r) => ({ d, r }))));
    const errors: string[] = [];
    for (const { d, r } of results) {
      if (r.ok) {
        if (r.env !== d.env) this.store.updateDevice(userId, d.token, { env: r.env });
        continue;
      }
      errors.push(r.error);
      this.log(`apns push failed (…${d.token.slice(-6)}): ${r.error}`);
      if (r.gone) this.store.updateDevice(userId, d.token, { gone: true });
    }
    return errors.length < results.length ? { ok: true } : { ok: false, error: errors[0] };
  }

  /** One push through Bark, whatever the rate (the app's "Send a test"). */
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
