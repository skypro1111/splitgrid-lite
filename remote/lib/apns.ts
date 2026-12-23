// Native pushes to the iPhone app through Apple's push service (APNs), for a build signed by a paid Apple team.
// The app sends its device token to `/api/push/device`; the relay posts alerts to APNs over HTTP/2 with a token
// (JWT) signed by the team's .p8 key. Off unless the APNS_* settings are given (see `loadApnsConfig`).
import { createPrivateKey, sign, type KeyObject } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { connect, constants, type ClientHttp2Session } from 'node:http2';
import type { AlertText } from './alerts';

export type ApnsEnv = 'production' | 'sandbox';
export const APNS_ORIGINS: Record<ApnsEnv, string> = {
  production: 'https://api.push.apple.com',
  sandbox: 'https://api.sandbox.push.apple.com',
};
const other = (e: ApnsEnv): ApnsEnv => (e === 'production' ? 'sandbox' : 'production');

export interface ApnsConfig {
  key: KeyObject;
  keyId: string;
  teamId: string;
  /** The app's bundle id. */
  topic: string;
}

const ID_RE = /^[A-Z0-9]{10}$/;
/** A device token as the app sends it: hex, 32 bytes today, longer allowed (Apple says not to assume the size). */
export const TOKEN_RE = /^[0-9a-f]{64,200}$/;

/**
 * APNS_KEY_FILE (the .p8 from the Apple developer account; APNS_KEY with its text also works), APNS_KEY_ID,
 * APNS_TEAM_ID, and APNS_TOPIC (default dev.splitgrid.remote). None set: null (APNs off). Some set: throws, naming
 * what is missing or wrong.
 */
export function loadApnsConfig(env: Record<string, string | undefined> = process.env): ApnsConfig | null {
  const names = ['APNS_KEY_FILE', 'APNS_KEY', 'APNS_KEY_ID', 'APNS_TEAM_ID'];
  if (!names.some((n) => env[n])) return null;
  const pem = env.APNS_KEY || (env.APNS_KEY_FILE ? readFileSync(env.APNS_KEY_FILE, 'utf8') : '');
  const keyId = env.APNS_KEY_ID ?? '';
  const teamId = env.APNS_TEAM_ID ?? '';
  const missing = [!pem && 'APNS_KEY_FILE', !keyId && 'APNS_KEY_ID', !teamId && 'APNS_TEAM_ID'].filter(Boolean);
  if (missing.length) throw new Error(`APNs: missing ${missing.join(', ')}`);
  if (!ID_RE.test(keyId) || !ID_RE.test(teamId)) throw new Error('APNs: APNS_KEY_ID and APNS_TEAM_ID are 10 letters or digits');
  let key: KeyObject;
  try {
    key = createPrivateKey(pem);
  } catch {
    throw new Error('APNs: the key is not a .p8 private key');
  }
  if (key.asymmetricKeyType !== 'ec') throw new Error('APNs: the key is not an EC (.p8) key');
  return { key, keyId, teamId, topic: env.APNS_TOPIC || 'dev.splitgrid.remote' };
}

const b64url = (b: Buffer | string) => Buffer.from(b).toString('base64url');

/** The provider token: an ES256 JWT with the key id and team id. */
export function apnsJwt(c: Pick<ApnsConfig, 'key' | 'keyId' | 'teamId'>, nowSec: number): string {
  const head = b64url(JSON.stringify({ alg: 'ES256', kid: c.keyId }));
  const claims = b64url(JSON.stringify({ iss: c.teamId, iat: nowSec }));
  const sig = sign('sha256', Buffer.from(`${head}.${claims}`), { key: c.key, dsaEncoding: 'ieee-p1363' });
  return `${head}.${claims}.${b64url(sig)}`;
}

/**
 * The push's JSON. `producerId` and `sessionId` sit at the top level, where the app reads them when it is tapped;
 * a permission or a question is time-sensitive (may break through Focus).
 */
export function apnsPayload(t: AlertText): Record<string, unknown> {
  const make = (body: string) => {
    const alert: Record<string, string> = { title: t.title, body };
    if (t.subtitle) alert.subtitle = t.subtitle;
    return {
      aps: { alert, sound: 'default', 'thread-id': t.thread, 'interruption-level': t.urgent ? 'time-sensitive' : 'active' },
      producerId: t.producerId,
      sessionId: t.sessionId,
    };
  };
  // APNs refuses more than 4 KB: emoji or CJK text, or long ids, can pass that within BODY_MAX characters.
  let chars = [...t.body];
  let p = make(t.body);
  while (Buffer.byteLength(JSON.stringify(p)) > PAYLOAD_MAX && chars.length) {
    const over = Buffer.byteLength(JSON.stringify(p)) - PAYLOAD_MAX;
    chars = chars.slice(0, Math.max(0, chars.length - Math.max(1, Math.ceil(over / 4)) - 1));
    p = make(`${chars.join('').trimEnd()}…`);
  }
  return p;
}

/** Bytes of a push's JSON, under APNs's 4096 with room to spare. */
export const PAYLOAD_MAX = 4000;

export interface ApnsResponse {
  status: number;
  /** APNs's `reason` on an error (BadDeviceToken, Unregistered, …). */
  reason?: string;
}

/** Posts one request to an APNs origin; injectable so tests need no network. */
export type ApnsTransport = (origin: string, path: string, headers: Record<string, string>, body: string) => Promise<ApnsResponse>;

/** HTTP/2 to Apple: one connection per origin, reopened when it closes. */
export function http2Transport(timeoutMs = 10_000): ApnsTransport & { close(): void } {
  const sessions = new Map<string, ClientHttp2Session>();
  const session = (origin: string) => {
    const s = sessions.get(origin);
    if (s && !s.closed && !s.destroyed) return s;
    const n = connect(origin);
    n.on('error', () => sessions.delete(origin));
    n.on('close', () => sessions.get(origin) === n && sessions.delete(origin));
    n.on('goaway', () => sessions.get(origin) === n && sessions.delete(origin));
    // Apple keeps idle connections; let the process exit anyway.
    n.unref();
    sessions.set(origin, n);
    return n;
  };
  const post: ApnsTransport = (origin, path, headers, body) =>
    new Promise((resolve, reject) => {
      const req = session(origin).request({ ':method': 'POST', ':path': path, ...headers });
      req.setTimeout(timeoutMs, () => req.close(constants.NGHTTP2_CANCEL));
      let status = 0;
      const parts: Buffer[] = [];
      req.on('response', (h) => (status = Number(h[':status'])));
      req.on('data', (c: Buffer) => parts.push(c));
      req.on('error', reject);
      req.on('close', () => {
        if (!status) return reject(new Error('no answer'));
        let reason: string | undefined;
        try {
          reason = (JSON.parse(Buffer.concat(parts).toString('utf8')) as { reason?: string }).reason;
        } catch {
          // An empty body on success.
        }
        resolve({ status, reason });
      });
      req.end(body);
    });
  return Object.assign(post, {
    close() {
      for (const s of sessions.values()) s.close();
      sessions.clear();
    },
  });
}

export type ApnsResult =
  | { ok: true; env: ApnsEnv }
  /** The token is dead (the app was removed, or the token belongs to no environment): forget it. */
  | { ok: false; gone: true; error: string }
  | { ok: false; gone: false; error: string };

export class Apns {
  private jwt: { token: string; at: number } | null = null;

  constructor(
    private readonly config: ApnsConfig,
    private readonly transport: ApnsTransport = http2Transport(),
    private readonly now: () => number = Date.now,
  ) {}

  get topic() {
    return this.config.topic;
  }

  /** Apple wants the same token reused, refreshed no more often than every 20 minutes and within the hour. */
  private token(): string {
    const now = this.now();
    if (!this.jwt || now - this.jwt.at > 50 * 60_000) this.jwt = { token: apnsJwt(this.config, Math.floor(now / 1000)), at: now };
    return this.jwt.token;
  }

  /**
   * One push to one device. `env` is where the app said its token comes from; on BadDeviceToken the other
   * environment is tried once (a Release build signed for development still uses the sandbox), and the result
   * names the one that took it.
   */
  async send(token: string, env: ApnsEnv, t: AlertText): Promise<ApnsResult> {
    const first = await this.post(token, env, t);
    if (first.ok || first.reason !== 'BadDeviceToken') return this.result(first, env);
    const second = await this.post(token, other(env), t);
    return this.result(second, other(env));
  }

  private result(r: { ok: boolean; status: number; reason?: string }, env: ApnsEnv): ApnsResult {
    if (r.ok) return { ok: true, env };
    const why = r.reason ?? (r.status ? `HTTP ${r.status}` : 'no answer');
    const gone = r.status === 410 || r.reason === 'BadDeviceToken' || r.reason === 'Unregistered' || r.reason === 'DeviceTokenNotForTopic';
    return { ok: false, gone, error: `APNs refused the push: ${why}` };
  }

  private async post(token: string, env: ApnsEnv, t: AlertText): Promise<{ ok: boolean; status: number; reason?: string }> {
    const headers: Record<string, string> = {
      authorization: `bearer ${this.token()}`,
      'apns-topic': this.config.topic,
      'apns-push-type': 'alert',
      'apns-priority': '10',
      // A newer alert of the same session replaces the older one (at most 64 bytes: the thread is 32 hex).
      'apns-collapse-id': t.thread,
      // Not worth showing a day later.
      'apns-expiration': String(Math.floor(this.now() / 1000) + 24 * 3600),
    };
    try {
      const r = await this.transport(APNS_ORIGINS[env], `/3/device/${token}`, headers, JSON.stringify(apnsPayload(t)));
      // The provider token was refused as stale: make a new one next time.
      if (r.reason === 'ExpiredProviderToken') this.jwt = null;
      return { ok: r.status === 200, status: r.status, reason: r.reason };
    } catch (e) {
      return { ok: false, status: 0, reason: `unreachable (${(e as Error).message})` };
    }
  }
}
