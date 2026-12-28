// Native pushes to the Android app through Firebase Cloud Messaging (FCM HTTP v1 API).
// The app registers its FCM token via `/api/push/device` or `pushRegister`; the relay exchanges a service-account
// RS256 JWT for a Google OAuth2 access token (cached until 60 s before expiry) and posts alerts to FCM. Off unless
// `FCM_SERVICE_ACCOUNT_JSON` or `FCM_SERVICE_ACCOUNT_FILE` is given (see `loadFcmConfig`).
import { createPrivateKey, sign, type KeyObject } from 'node:crypto';
import { readFileSync } from 'node:fs';
import type { AlertText } from './alerts';

export const FCM_SCOPE = 'https://www.googleapis.com/auth/firebase.messaging';
export const FCM_TOKEN_URL = 'https://oauth2.googleapis.com/token';
export const FCM_CHANNEL_ID = 'splitgrid_alerts';
/** Bytes of an FCM message's JSON, under FCM's 4096-byte payload limit with room to spare. */
export const FCM_PAYLOAD_MAX = 4000;
/** Printable ASCII non-whitespace token (FCM registration tokens are ~140-200 chars, up to 4096). */
export const FCM_TOKEN_RE = /^[\x21-\x7e]{20,4096}$/;

const PROJECT_ID_RE = /^[a-zA-Z0-9-]+$/;

export interface FcmConfig {
  projectId: string;
  clientEmail: string;
  privateKey: KeyObject;
  tokenUri: string;
}

interface RawServiceAccount {
  project_id?: unknown;
  client_email?: unknown;
  private_key?: unknown;
  token_uri?: unknown;
}

/**
 * Parses a Firebase service account JSON string (either raw JSON or base64-encoded JSON).
 * Throws a readable error starting with `FCM:` when malformed or missing required fields.
 */
export function parseServiceAccount(raw: string): FcmConfig {
  const trimmed = raw.trim();
  let jsonText = trimmed;
  if (!trimmed.startsWith('{')) {
    try {
      jsonText = Buffer.from(trimmed, 'base64').toString('utf8').trim();
    } catch {
      throw new Error('FCM: service account is not valid JSON or base64');
    }
  }
  let parsed: unknown;
  try {
    parsed = JSON.parse(jsonText);
  } catch {
    throw new Error('FCM: service account is not valid JSON or base64');
  }
  if (typeof parsed !== 'object' || parsed === null || Array.isArray(parsed)) {
    throw new Error('FCM: service account must be a JSON object');
  }
  const sa = parsed as RawServiceAccount;
  const projectId = typeof sa.project_id === 'string' ? sa.project_id.trim() : '';
  const clientEmail = typeof sa.client_email === 'string' ? sa.client_email.trim() : '';
  const privateKeyRaw = typeof sa.private_key === 'string' ? sa.private_key : '';
  const missing = [!projectId && 'project_id', !clientEmail && 'client_email', !privateKeyRaw && 'private_key'].filter(Boolean);
  if (missing.length) throw new Error(`FCM: service account missing ${missing.join(', ')}`);
  if (!PROJECT_ID_RE.test(projectId)) throw new Error('FCM: invalid project_id');
  let privateKey: KeyObject;
  try {
    privateKey = createPrivateKey(privateKeyRaw.replace(/\\n/g, '\n'));
  } catch {
    throw new Error('FCM: private_key is not a valid PEM private key');
  }
  if (privateKey.asymmetricKeyType !== 'rsa') throw new Error('FCM: private_key must be an RSA key');
  const tokenUri = typeof sa.token_uri === 'string' && sa.token_uri.startsWith('https://') ? sa.token_uri : FCM_TOKEN_URL;
  return { projectId, clientEmail, privateKey, tokenUri };
}

/**
 * Reads `FCM_SERVICE_ACCOUNT_JSON` (raw JSON or base64) or `FCM_SERVICE_ACCOUNT_FILE` (path to JSON file).
 * Neither set: null (FCM off). Set and unreadable or invalid: throws.
 */
export function loadFcmConfig(env: Record<string, string | undefined> = process.env): FcmConfig | null {
  const inline = env.FCM_SERVICE_ACCOUNT_JSON?.trim();
  const file = env.FCM_SERVICE_ACCOUNT_FILE?.trim();
  if (!inline && !file) return null;
  let raw: string;
  if (inline) {
    raw = inline;
  } else {
    try {
      raw = readFileSync(file!, 'utf8');
    } catch (e) {
      throw new Error(`FCM: could not read FCM_SERVICE_ACCOUNT_FILE: ${(e as Error).message}`);
    }
  }
  return parseServiceAccount(raw);
}

const b64url = (b: Buffer | string) => Buffer.from(b).toString('base64url');

/** Mints a 1-hour RS256 JWT assertion for Google OAuth2 service-account token exchange. */
export function fcmJwt(c: Pick<FcmConfig, 'clientEmail' | 'privateKey' | 'tokenUri'>, nowSec: number): string {
  const head = b64url(JSON.stringify({ alg: 'RS256', typ: 'JWT' }));
  const claims = b64url(
    JSON.stringify({
      iss: c.clientEmail,
      scope: FCM_SCOPE,
      aud: c.tokenUri,
      iat: nowSec,
      exp: nowSec + 3600,
    }),
  );
  const sig = sign('sha256', Buffer.from(`${head}.${claims}`), c.privateKey);
  return `${head}.${claims}.${b64url(sig)}`;
}

/**
 * The FCM HTTP v1 message JSON. `data` carries all strings for deep-linking on tap; `android.notification.tag`
 * collapses alerts per session, matching APNs `apns-collapse-id`.
 */
export function fcmPayload(token: string, t: AlertText): Record<string, unknown> {
  const fullBody = t.subtitle ? `${t.subtitle}\n${t.body}` : t.body;
  const make = (body: string) => ({
    message: {
      token,
      notification: { title: t.title, body },
      data: {
        producerId: String(t.producerId ?? ''),
        workspaceId: String(t.workspaceId ?? ''),
        sessionId: String(t.sessionId ?? ''),
        kind: String(t.kind ?? ''),
      },
      android: {
        priority: 'HIGH',
        notification: {
          channel_id: FCM_CHANNEL_ID,
          tag: t.thread,
        },
      },
    },
  });
  let chars = [...fullBody];
  let p = make(fullBody);
  while (Buffer.byteLength(JSON.stringify(p)) > FCM_PAYLOAD_MAX && chars.length) {
    const over = Buffer.byteLength(JSON.stringify(p)) - FCM_PAYLOAD_MAX;
    chars = chars.slice(0, Math.max(0, chars.length - Math.max(1, Math.ceil(over / 4)) - 1));
    p = make(`${chars.join('').trimEnd()}…`);
  }
  return p;
}

export type FcmResult =
  | { ok: true }
  /** The registration token is permanently invalid or unregistered: forget it. */
  | { ok: false; gone: true; error: string }
  | { ok: false; gone: false; error: string };

export type FcmFetch = (input: string, init?: RequestInit) => Promise<Response>;

export interface FcmOptions {
  fetch?: FcmFetch;
  now?: () => number;
  timeoutMs?: number;
}

interface FcmErrorBody {
  error?: {
    code?: number;
    message?: string;
    status?: string;
    details?: Array<{
      '@type'?: string;
      errorCode?: string;
      fieldViolations?: Array<{ field?: string; description?: string }>;
    }>;
  };
}

/** Classifies a non-2xx FCM HTTP v1 response into permanent invalid token (`gone: true`) vs transient (`gone: false`). */
export function classifyFcmError(status: number, body: unknown): { gone: boolean; why: string } {
  const err = (body as FcmErrorBody | null)?.error;
  const apiStatus = typeof err?.status === 'string' ? err.status : undefined;
  const message = typeof err?.message === 'string' ? err.message : '';
  const details = Array.isArray(err?.details) ? err.details : [];
  const fcmDetail = details.find((d) => typeof d?.errorCode === 'string');
  const fcmCode = fcmDetail?.errorCode;

  const tokenFieldViolation = details.some(
    (d) => Array.isArray(d?.fieldViolations) && d.fieldViolations.some((fv) => fv?.field === 'message.token' || fv?.field === 'token'),
  );
  const invalidTokenMsg = /registration token|not a valid fcm/i.test(message);

  const gone =
    fcmCode === 'UNREGISTERED' ||
    apiStatus === 'UNREGISTERED' ||
    ((fcmCode === 'INVALID_ARGUMENT' || apiStatus === 'INVALID_ARGUMENT') && (invalidTokenMsg || tokenFieldViolation));

  const code = fcmCode ?? apiStatus ?? `HTTP ${status}`;
  const why = message ? `${code} (${message.slice(0, 160)})` : code;
  return { gone, why };
}

/** Refresh the cached OAuth2 access token when less than 60 s remain before expiry. */
const TOKEN_REFRESH_MARGIN_MS = 60_000;

export class Fcm {
  private readonly fetchImpl: FcmFetch;
  private readonly now: () => number;
  private readonly timeoutMs: number;
  private accessToken: { value: string; expiresAt: number } | null = null;
  private refreshing: Promise<string> | null = null;

  constructor(
    private readonly config: FcmConfig,
    opts: FcmOptions = {},
  ) {
    this.fetchImpl = opts.fetch ?? ((input, init) => fetch(input, init));
    this.now = opts.now ?? Date.now;
    this.timeoutMs = opts.timeoutMs ?? 10_000;
  }

  get projectId() {
    return this.config.projectId;
  }

  private signal(): AbortSignal | undefined {
    return this.timeoutMs > 0 ? AbortSignal.timeout(this.timeoutMs) : undefined;
  }

  /** Returns a cached Google OAuth2 access token, refreshing when within 60 s of expiry. */
  async getAccessToken(): Promise<string> {
    const now = this.now();
    if (this.accessToken && now < this.accessToken.expiresAt - TOKEN_REFRESH_MARGIN_MS) {
      return this.accessToken.value;
    }
    if (this.refreshing) return this.refreshing;
    this.refreshing = this.exchangeToken().finally(() => {
      this.refreshing = null;
    });
    return this.refreshing;
  }

  private async exchangeToken(): Promise<string> {
    const now = this.now();
    const assertion = fcmJwt(this.config, Math.floor(now / 1000));
    const body = `grant_type=${encodeURIComponent('urn:ietf:params:oauth:grant-type:jwt-bearer')}&assertion=${encodeURIComponent(assertion)}`;
    const res = await this.fetchImpl(this.config.tokenUri, {
      method: 'POST',
      headers: { 'content-type': 'application/x-www-form-urlencoded' },
      body,
      signal: this.signal(),
    });
    const data = (await res.json().catch(() => null)) as { access_token?: unknown; expires_in?: unknown; error?: unknown; error_description?: unknown } | null;
    if (!res.ok || typeof data?.access_token !== 'string' || !data.access_token) {
      const detail = typeof data?.error_description === 'string' ? data.error_description : typeof data?.error === 'string' ? data.error : `HTTP ${res.status}`;
      throw new Error(`OAuth2 token exchange failed: ${detail}`);
    }
    const expiresInSec = typeof data.expires_in === 'number' && Number.isFinite(data.expires_in) && data.expires_in > 0 ? data.expires_in : 3600;
    this.accessToken = { value: data.access_token, expiresAt: now + expiresInSec * 1000 };
    return data.access_token;
  }

  /** Sends one FCM HTTP v1 push notification to a single device token. Retries once on 401 with a fresh token. */
  async send(token: string, t: AlertText): Promise<FcmResult> {
    const first = await this.post(token, t);
    if (first.status !== 401) return first.result;
    // Cached token may have been revoked or expired early: clear cache and retry once.
    this.accessToken = null;
    return (await this.post(token, t)).result;
  }

  private async post(token: string, t: AlertText): Promise<{ status: number; result: FcmResult }> {
    let bearer: string;
    try {
      bearer = await this.getAccessToken();
    } catch (e) {
      return { status: 0, result: { ok: false, gone: false, error: `FCM auth failed: ${(e as Error).message}` } };
    }
    const url = `https://fcm.googleapis.com/v1/projects/${encodeURIComponent(this.config.projectId)}/messages:send`;
    try {
      const res = await this.fetchImpl(url, {
        method: 'POST',
        headers: {
          authorization: `Bearer ${bearer}`,
          'content-type': 'application/json; charset=utf-8',
        },
        body: JSON.stringify(fcmPayload(token, t)),
        signal: this.signal(),
      });
      if (res.ok) return { status: res.status, result: { ok: true } };
      const body = await res.json().catch(() => null);
      const { gone, why } = classifyFcmError(res.status, body);
      return { status: res.status, result: { ok: false, gone, error: `FCM refused the push: ${why}` } };
    } catch (e) {
      return { status: 0, result: { ok: false, gone: false, error: `FCM refused the push: unreachable (${(e as Error).message})` } };
    }
  }
}
