// Push notifications when a session needs the person while no app of theirs is in front, natively through APNs
// (`apns.ts`) for iOS and FCM (`fcm.ts`) for Android to the phones the app registered, when configured. Tapping one
// opens the session in SplitGrid. The device tokens and the mutes are set from the mobile apps and kept per user in DATA_DIR.
import { mkdirSync, readFileSync, renameSync, writeFileSync } from 'node:fs';
import { dirname } from 'node:path';
import type { AlertText } from './alerts';
import { TOKEN_RE, type Apns, type ApnsEnv } from './apns';
import { FCM_TOKEN_RE, type Fcm } from './fcm';
import type { MuteSet, Mutes } from './protocol';

export type { Mutes } from './protocol';

export type PushPlatform = 'apns' | 'fcm';

/** A phone of the user's that takes native pushes (APNs for iOS, FCM for Android). */
export interface Device {
  /** Push platform; omitted in older saved files, which default to `'apns'`. */
  platform?: PushPlatform;
  token: string;
  /** APNs environment (`'production' | 'sandbox'`); omitted for FCM devices. */
  env?: ApnsEnv;
  /** When the app last sent it (ms). */
  at: number;
}

/** Most phones per user: an older token is dropped for a newer one. */
export const MAX_DEVICES = 10;

export const devicePlatform = (d: Pick<Device, 'platform'>): PushPlatform => d.platform ?? 'apns';

export const isValidDeviceToken = (platform: PushPlatform, token: string): boolean =>
  platform === 'fcm' ? FCM_TOKEN_RE.test(token) : TOKEN_RE.test(token);

const isDevice = (d: unknown): d is Device => {
  if (typeof d !== 'object' || d === null) return false;
  const x = d as Device;
  if (typeof x.token !== 'string' || typeof x.at !== 'number' || !Number.isFinite(x.at)) return false;
  if (x.platform === 'fcm') return FCM_TOKEN_RE.test(x.token);
  if (x.platform !== undefined && x.platform !== 'apns') return false;
  return TOKEN_RE.test(x.token) && (x.env === 'production' || x.env === 'sandbox');
};

/** Most mutes of each kind per user: the oldest goes for a new one. */
export const MAX_MUTES = 1000;
const MUTE_ID_MAX = 512;
const muteKey = (producerId: string, id: string) => `${producerId}\n${id}`;
const isMuteId = (v: unknown): v is string => typeof v === 'string' && v.length > 0 && v.length <= MUTE_ID_MAX && !v.includes('\n');

/** A user's mutes as kept: global mute flag plus `producerId\nid` keys, oldest first. */
interface MuteSets {
  all: boolean;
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
        const sets: MuteSets = { all: x?.all === true, workspaces: new Set(), sessions: new Set() };
        for (const w of Array.isArray(x?.workspaces) ? x.workspaces : []) if (isMuteId(w?.producerId) && isMuteId(w?.workspaceId)) sets.workspaces.add(muteKey(w.producerId, w.workspaceId));
        for (const v of Array.isArray(x?.sessions) ? x.sessions : []) if (isMuteId(v?.producerId) && isMuteId(v?.sessionId)) sets.sessions.add(muteKey(v.producerId, v.sessionId));
        if (sets.all || sets.workspaces.size || sets.sessions.size) this.muted.set(id, sets);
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
  addDevice(userId: string, token: string, env: ApnsEnv, at: number): void;
  addDevice(userId: string, device: { platform: 'fcm'; token: string; at: number }): void;
  addDevice(userId: string, device: { platform?: 'apns'; token: string; env: ApnsEnv; at: number }): void;
  addDevice(userId: string, device: Device): void;
  addDevice(userId: string, tokenOrDevice: string | Device, env?: ApnsEnv, at?: number) {
    let device: Device;
    if (typeof tokenOrDevice === 'string') {
      device = { token: tokenOrDevice, env: env ?? 'production', at: at ?? Date.now() };
    } else if (tokenOrDevice.platform === 'fcm') {
      device = { platform: 'fcm', token: tokenOrDevice.token, at: tokenOrDevice.at };
    } else {
      device = {
        ...(tokenOrDevice.platform ? { platform: tokenOrDevice.platform } : {}),
        token: tokenOrDevice.token,
        env: tokenOrDevice.env ?? 'production',
        at: tokenOrDevice.at,
      };
    }
    const platform = devicePlatform(device);
    this.forget(platform, device.token);
    const list = [...this.devices(userId), device].slice(-MAX_DEVICES);
    this.phones.set(userId, list);
    this.save();
  }

  /** Removes a token from this user (the app signed out); false if it wasn't theirs. */
  removeDevice(userId: string, token: string, platform: PushPlatform = 'apns'): boolean {
    const list = this.devices(userId);
    if (!list.some((d) => devicePlatform(d) === platform && d.token === token)) return false;
    this.setDevices(
      userId,
      list.filter((d) => !(devicePlatform(d) === platform && d.token === token)),
    );
    this.save();
    return true;
  }

  /** After a push: a dead token goes, and an APNs token that worked in the other environment keeps that one. */
  updateDevice(userId: string, token: string, change: { gone: true } | { env: ApnsEnv }, platform: PushPlatform = 'apns') {
    const list = this.devices(userId);
    const match = (d: Device) => devicePlatform(d) === platform && d.token === token;
    const next = 'gone' in change ? list.filter((d) => !match(d)) : list.map((d) => (match(d) ? { ...d, env: change.env } : d));
    if (JSON.stringify(next) === JSON.stringify(list)) return;
    this.setDevices(userId, next);
    this.save();
  }

  mutes(userId: string): Mutes {
    const m = this.muted.get(userId);
    const split = (k: string) => k.split('\n') as [string, string];
    return {
      all: m?.all ?? false,
      workspaces: [...(m?.workspaces ?? [])].map(split).map(([producerId, workspaceId]) => ({ producerId, workspaceId })),
      sessions: [...(m?.sessions ?? [])].map(split).map(([producerId, sessionId]) => ({ producerId, sessionId })),
    };
  }

  /** Mutes or unmutes all notifications for this user. */
  setMuteAll(userId: string, muted: boolean): void {
    const m = this.muted.get(userId) ?? { all: false, workspaces: new Set<string>(), sessions: new Set<string>() };
    m.all = muted;
    if (m.all || m.workspaces.size || m.sessions.size) this.muted.set(userId, m);
    else this.muted.delete(userId);
    this.save();
  }

  /** Mutes or unmutes one workspace or session; false for ids that can't be one. */
  setMuted(userId: string, kind: 'workspace' | 'session', producerId: unknown, id: unknown, muted: boolean): boolean {
    if (!isMuteId(producerId) || !isMuteId(id)) return false;
    const m = this.muted.get(userId) ?? { all: false, workspaces: new Set<string>(), sessions: new Set<string>() };
    const set = kind === 'workspace' ? m.workspaces : m.sessions;
    const key = muteKey(producerId, id);
    set.delete(key);
    if (muted) {
      set.add(key);
      while (set.size > MAX_MUTES) set.delete(set.values().next().value!);
    }
    if (m.all || m.workspaces.size || m.sessions.size) this.muted.set(userId, m);
    else this.muted.delete(userId);
    this.save();
    return true;
  }

  /** All notifications, the session, or its workspace is muted. */
  isMuted(userId: string, producerId: string, workspaceId: string, sessionId: string): boolean {
    const m = this.muted.get(userId);
    return !!m && (m.all || m.sessions.has(muteKey(producerId, sessionId)) || m.workspaces.has(muteKey(producerId, workspaceId)));
  }

  private forget(platform: PushPlatform, token: string) {
    for (const [id, list] of this.phones) {
      if (list.some((d) => devicePlatform(d) === platform && d.token === token)) {
        this.setDevices(
          id,
          list.filter((d) => !(devicePlatform(d) === platform && d.token === token)),
        );
      }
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

export type MuteRequestResult = { ok: true; mutes: Mutes } | { ok: false; status: number; error: string };

/** Applies a `PUT /api/push/mute` JSON body to `store` and returns the updated `Mutes` or a 400 error. */
export function applyMuteRequest(store: PushStore, userId: string, b: Record<string, unknown>): MuteRequestResult {
  if (b.kind !== 'all' && b.kind !== 'workspace' && b.kind !== 'session') {
    return { ok: false, status: 400, error: 'kind: all, workspace or session' };
  }
  const muted = b.muted === true || b.muted === 'true';
  if (b.kind === 'all') {
    store.setMuteAll(userId, muted);
    return { ok: true, mutes: store.mutes(userId) };
  }
  if (!store.setMuted(userId, b.kind, b.producerId, b.id, muted)) {
    return { ok: false, status: 400, error: 'producerId and id: the ids to mute' };
  }
  return { ok: true, mutes: store.mutes(userId) };
}

/** Applies a producer's `muteSet` WS frame to `store` and returns the updated `Mutes`, or null if refused. */
export function applyProducerMuteSet(store: PushStore, userId: string, producerId: string, msg: MuteSet): Mutes | null {
  if (msg.kind === 'all') {
    store.setMuteAll(userId, msg.muted);
    return store.mutes(userId);
  }
  if (!store.setMuted(userId, 'workspace', producerId, msg.workspaceId, msg.muted)) return null;
  return store.mutes(userId);
}

export interface PusherOptions {
  now?: () => number;
  log?: (msg: string) => void;
  /** Pushes per user, so a session flapping between states can't flood the phone. */
  rateLimit?: { count: number; windowMs: number };
  /** Native pushes to iOS (null: APNs not configured). */
  apns?: Apns | null;
  /** Native pushes to Android (null: FCM not configured). */
  fcm?: Fcm | null;
}

export type PushResult = { ok: true } | { ok: false; error: string };

export class Pusher {
  private readonly now: () => number;
  private readonly log: (msg: string) => void;
  private readonly rate: { count: number; windowMs: number };
  private readonly sent = new Map<string, number[]>();
  readonly apns: Apns | null;
  readonly fcm: Fcm | null;

  constructor(
    readonly store: PushStore,
    opts: PusherOptions = {},
  ) {
    this.now = opts.now ?? Date.now;
    this.log = opts.log ?? (() => {});
    this.rate = opts.rateLimit ?? { count: 30, windowMs: 60_000 };
    this.apns = opts.apns ?? null;
    this.fcm = opts.fcm ?? null;
  }

  private canDeliver(d: Device): boolean {
    return devicePlatform(d) === 'fcm' ? !!this.fcm : !!this.apns;
  }

  /** How the user's alerts would go now: to their phones natively, or not at all. */
  route(userId: string): 'native' | null {
    return this.store.devices(userId).some((d) => this.canDeliver(d)) ? 'native' : null;
  }

  /** An alert from the relay, within the rate, to the user's phones (APNs/FCM configured, a phone registered). Never throws. */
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

  /** One push to each of the user's deliverable phones, whatever the rate; ok if any took it. Dead tokens are forgotten. */
  async sendNative(userId: string, t: AlertText): Promise<PushResult> {
    const apns = this.apns;
    const fcm = this.fcm;
    const devices = this.store.devices(userId);
    if (!apns && !fcm) return { ok: false, error: 'This relay has no APNs key.' };
    if (!devices.length) return { ok: false, error: 'No phone is registered for pushes.' };
    const deliverable = devices.filter((d) => this.canDeliver(d));
    if (!deliverable.length) {
      const onlyFcm = devices.every((d) => devicePlatform(d) === 'fcm');
      return { ok: false, error: onlyFcm ? 'This relay has no FCM service account.' : 'This relay has no APNs key.' };
    }
    const results = await Promise.all(
      deliverable.map(async (d) => {
        const platform = devicePlatform(d);
        if (platform === 'fcm') {
          const r = await fcm!.send(d.token, t);
          return { d, platform, r } as const;
        }
        const r = await apns!.send(d.token, d.env ?? 'production', t);
        return { d, platform, r } as const;
      }),
    );
    const errors: string[] = [];
    for (const item of results) {
      if (item.platform === 'fcm') {
        if (item.r.ok) continue;
        errors.push(item.r.error);
        this.log(`fcm push failed (…${item.d.token.slice(-6)}): ${item.r.error}`);
        if (item.r.gone) this.store.updateDevice(userId, item.d.token, { gone: true }, 'fcm');
      } else {
        if (item.r.ok) {
          if (item.r.env !== item.d.env) this.store.updateDevice(userId, item.d.token, { env: item.r.env }, 'apns');
          continue;
        }
        errors.push(item.r.error);
        this.log(`apns push failed (…${item.d.token.slice(-6)}): ${item.r.error}`);
        if (item.r.gone) this.store.updateDevice(userId, item.d.token, { gone: true }, 'apns');
      }
    }
    return errors.length < results.length ? { ok: true } : { ok: false, error: errors[0] };
  }
}
