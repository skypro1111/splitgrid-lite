// Push notifications when a session needs the person while no app of theirs is in front, natively through APNs
// (`apns.ts`) to the phones the app registered, when the relay has an APNs key. Tapping one opens the session in
// SplitGrid. The device tokens and the mutes are set from the iPhone app and kept per user in DATA_DIR.
import { mkdirSync, readFileSync, renameSync, writeFileSync } from 'node:fs';
import { dirname } from 'node:path';
import type { AlertText } from './alerts';
import { TOKEN_RE, type Apns, type ApnsEnv } from './apns';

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
 * Native-push devices and mutes by user id, in one JSON file (none: kept in memory only). The file is
 * `{devices: {<id>: Device[]}, mutes: {<id>: Mutes}}`. An older file's `users` (the Bark keys of relays that still
 * pushed through Bark) is dropped and the file written again without it at once, so those keys leave the disk.
 */
export class PushStore {
  private readonly phones = new Map<string, Device[]>();
  private readonly muted = new Map<string, MuteSets>();

  constructor(
    private readonly file: string | null,
    private readonly log: (msg: string) => void = () => {},
  ) {
    if (!file) return;
    try {
      const data = JSON.parse(readFileSync(file, 'utf8')) as { users?: unknown; devices?: Record<string, unknown>; mutes?: Record<string, unknown> };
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
      if ('users' in data) {
        this.save();
        this.log('push settings: Bark keys removed');
      }
    } catch (e) {
      if ((e as NodeJS.ErrnoException).code !== 'ENOENT') this.log(`push settings unreadable: ${(e as Error).message}`);
    }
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
    const data = { devices: Object.fromEntries(this.phones), ...(this.muted.size ? { mutes } : {}) };
    writeFileSync(tmp, JSON.stringify(data), { mode: 0o600 });
    renameSync(tmp, this.file);
  }
}

export interface PusherOptions {
  now?: () => number;
  log?: (msg: string) => void;
  /** Pushes per user, so a session flapping between states can't flood the phone. */
  rateLimit?: { count: number; windowMs: number };
  /** Native pushes (null: APNs not configured). */
  apns?: Apns | null;
}

export type PushResult = { ok: true } | { ok: false; error: string };

export class Pusher {
  private readonly now: () => number;
  private readonly log: (msg: string) => void;
  private readonly rate: { count: number; windowMs: number };
  private readonly sent = new Map<string, number[]>();
  readonly apns: Apns | null;

  constructor(
    readonly store: PushStore,
    opts: PusherOptions = {},
  ) {
    this.now = opts.now ?? Date.now;
    this.log = opts.log ?? (() => {});
    this.rate = opts.rateLimit ?? { count: 30, windowMs: 60_000 };
    this.apns = opts.apns ?? null;
  }

  /** How the user's alerts would go now: to their phones natively, or not at all. */
  route(userId: string): 'native' | null {
    return this.apns && this.store.devices(userId).length ? 'native' : null;
  }

  /** An alert from the relay, within the rate, to the user's phones (APNs configured, a phone registered). Never throws. */
  notify(userId: string, t: AlertText): Promise<PushResult> {
    if (!this.route(userId)) return Promise.resolve({ ok: false, error: 'not set up' });
    const now = this.now();
    const times = (this.sent.get(userId) ?? []).filter((x) => now - x < this.rate.windowMs);
    if (times.length >= this.rate.count) {
      this.sent.set(userId, times);
      return Promise.resolve({ ok: false, error: 'rate limited' });
    }
    times.push(now);
    this.sent.set(userId, times);
    return this.sendNative(userId, t);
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
}
