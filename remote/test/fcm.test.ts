import { generateKeyPairSync, verify } from 'node:crypto';
import { mkdtempSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { describe, expect, it } from 'vitest';
import type { AlertText } from '../lib/alerts';
import { loadServerConfig } from '../lib/config';
import {
  classifyFcmError,
  Fcm,
  FCM_CHANNEL_ID,
  FCM_PAYLOAD_MAX,
  FCM_SCOPE,
  FCM_TOKEN_RE,
  FCM_TOKEN_URL,
  fcmJwt,
  fcmPayload,
  loadFcmConfig,
  parseServiceAccount,
  type FcmFetch,
} from '../lib/fcm';

const { privateKey, publicKey } = generateKeyPairSync('rsa', { modulusLength: 2048 });
const PEM = privateKey.export({ type: 'pkcs8', format: 'pem' }) as string;
const SA = {
  type: 'service_account',
  project_id: 'splitgrid-android-123',
  client_email: 'fcm-relay@splitgrid-android-123.iam.gserviceaccount.com',
  private_key: PEM,
  token_uri: FCM_TOKEN_URL,
};
const SA_JSON = JSON.stringify(SA);
const SA_B64 = Buffer.from(SA_JSON, 'utf8').toString('base64');
const config = () => loadFcmConfig({ FCM_SERVICE_ACCOUNT_JSON: SA_JSON })!;

const FCM_TOKEN = 'fcmToken_AbCdEf0123456789:APA91bHun4MxP5egoKMwt2KZFBaFUH-1RYqx';

const alert = (over: Partial<AlertText> = {}): AlertText => ({
  title: 'Claude Code · Permission needed',
  subtitle: 'Main › splitgrid-rs',
  body: 'Fix tests\nBash: rm -rf build',
  urgent: true,
  producerId: 'dev1:env1',
  workspaceId: 'ws1',
  sessionId: 'sess1',
  kind: 'permission',
  thread: '0123456789abcdef0123456789abcdef',
  ...over,
});

const jsonResponse = (status: number, body: unknown) =>
  new Response(JSON.stringify(body), { status, headers: { 'content-type': 'application/json' } });

describe('loadFcmConfig & parseServiceAccount', () => {
  it('returns null when neither env var is set', () => {
    expect(loadFcmConfig({})).toBeNull();
    expect(loadFcmConfig({ FCM_SERVICE_ACCOUNT_JSON: '   ' })).toBeNull();
  });

  it('loads raw JSON and base64-encoded JSON from FCM_SERVICE_ACCOUNT_JSON', () => {
    const raw = loadFcmConfig({ FCM_SERVICE_ACCOUNT_JSON: SA_JSON })!;
    expect(raw.projectId).toBe(SA.project_id);
    expect(raw.clientEmail).toBe(SA.client_email);
    expect(raw.tokenUri).toBe(FCM_TOKEN_URL);

    const b64 = loadFcmConfig({ FCM_SERVICE_ACCOUNT_JSON: SA_B64 })!;
    expect(b64.projectId).toBe(SA.project_id);
    expect(b64.clientEmail).toBe(SA.client_email);
  });

  it('loads service account JSON from FCM_SERVICE_ACCOUNT_FILE and wires into loadServerConfig', () => {
    const file = join(mkdtempSync(join(tmpdir(), 'fcm-')), 'sa.json');
    writeFileSync(file, SA_JSON);
    const c = loadFcmConfig({ FCM_SERVICE_ACCOUNT_FILE: file })!;
    expect(c.projectId).toBe(SA.project_id);

    const sc = loadServerConfig({ NODE_ENV: 'development', DEV_FAKE_AUTH: '1', FCM_SERVICE_ACCOUNT_FILE: file });
    expect(sc.fcm?.projectId).toBe(SA.project_id);
    expect(loadServerConfig({ NODE_ENV: 'development', DEV_FAKE_AUTH: '1' }).fcm).toBeNull();
  });

  it('rejects malformed JSON, missing fields, bad project_id, non-RSA keys and unreadable files', () => {
    expect(() => parseServiceAccount('not-json-at-all!!!')).toThrow(/FCM:.*valid JSON/);
    expect(() => parseServiceAccount(JSON.stringify({ project_id: 'p' }))).toThrow(/client_email, private_key/);
    expect(() => parseServiceAccount(JSON.stringify({ ...SA, project_id: 'bad/project' }))).toThrow(/project_id/);
    expect(() => parseServiceAccount(JSON.stringify({ ...SA, private_key: 'not a key' }))).toThrow(/PEM/);
    const ec = generateKeyPairSync('ec', { namedCurve: 'P-256' }).privateKey.export({ type: 'pkcs8', format: 'pem' }) as string;
    expect(() => parseServiceAccount(JSON.stringify({ ...SA, private_key: ec }))).toThrow(/RSA/);
    expect(() => loadFcmConfig({ FCM_SERVICE_ACCOUNT_FILE: '/nonexistent/path/sa.json' })).toThrow(/could not read/);
  });

  it('validates FCM token format', () => {
    expect(FCM_TOKEN_RE.test(FCM_TOKEN)).toBe(true);
    expect(FCM_TOKEN_RE.test('short')).toBe(false);
    expect(FCM_TOKEN_RE.test('has space in token 1234567890')).toBe(false);
    expect(FCM_TOKEN_RE.test('x'.repeat(4097))).toBe(false);
  });
});

describe('fcmJwt', () => {
  it('mints an RS256 JWT assertion verifiable with the RSA public key', () => {
    const jwt = fcmJwt(config(), 1_700_000_000);
    const [h, c, sig] = jwt.split('.');
    expect(JSON.parse(Buffer.from(h, 'base64url').toString())).toEqual({ alg: 'RS256', typ: 'JWT' });
    expect(JSON.parse(Buffer.from(c, 'base64url').toString())).toEqual({
      iss: SA.client_email,
      scope: FCM_SCOPE,
      aud: FCM_TOKEN_URL,
      iat: 1_700_000_000,
      exp: 1_700_003_600,
    });
    expect(verify('sha256', Buffer.from(`${h}.${c}`), publicKey, Buffer.from(sig, 'base64url'))).toBe(true);
  });
});

describe('fcmPayload', () => {
  it('builds FCM HTTP v1 payload with notification, string data fields, and high-priority Android config', () => {
    expect(fcmPayload(FCM_TOKEN, alert())).toEqual({
      message: {
        token: FCM_TOKEN,
        notification: {
          title: 'Claude Code · Permission needed',
          body: 'Main › splitgrid-rs\nFix tests\nBash: rm -rf build',
        },
        data: {
          producerId: 'dev1:env1',
          workspaceId: 'ws1',
          sessionId: 'sess1',
          kind: 'permission',
        },
        android: {
          priority: 'HIGH',
          notification: {
            channel_id: FCM_CHANNEL_ID,
            tag: '0123456789abcdef0123456789abcdef',
          },
        },
      },
    });
    const noSub = fcmPayload(FCM_TOKEN, alert({ subtitle: '', workspaceId: undefined, kind: undefined })) as {
      message: { notification: { body: string }; data: Record<string, string> };
    };
    expect(noSub.message.notification.body).toBe('Fix tests\nBash: rm -rf build');
    expect(noSub.message.data).toEqual({ producerId: 'dev1:env1', workspaceId: '', sessionId: 'sess1', kind: '' });
  });

  it('clips oversized multi-byte bodies to stay under FCM_PAYLOAD_MAX', () => {
    const big = alert({ body: '😀'.repeat(1200), producerId: 'p'.repeat(400), sessionId: 's'.repeat(400) });
    const p = fcmPayload(FCM_TOKEN, big) as { message: { notification: { body: string } } };
    expect(Buffer.byteLength(JSON.stringify(p))).toBeLessThanOrEqual(FCM_PAYLOAD_MAX);
    expect(p.message.notification.body.endsWith('…')).toBe(true);
  });
});

describe('Fcm.send and OAuth2 token caching', () => {
  it('exchanges JWT once, posts FCM v1 message, and caches token until 60 s before expiry', async () => {
    let now = 1_700_000_000_000;
    const calls: { url: string; headers: Record<string, string>; body: string }[] = [];
    let tokenSeq = 0;

    const fakeFetch: FcmFetch = async (url, init) => {
      calls.push({
        url,
        headers: (init?.headers as Record<string, string>) ?? {},
        body: String(init?.body ?? ''),
      });
      if (url === FCM_TOKEN_URL) {
        return jsonResponse(200, { access_token: `ya29.tok-${++tokenSeq}`, expires_in: 3600 });
      }
      return jsonResponse(200, { name: `projects/${SA.project_id}/messages/m1` });
    };

    const fcm = new Fcm(config(), { fetch: fakeFetch, now: () => now });

    expect(await fcm.send(FCM_TOKEN, alert())).toEqual({ ok: true });
    expect(calls).toHaveLength(2);
    expect(calls[0].url).toBe(FCM_TOKEN_URL);
    expect(calls[0].body).toContain('grant_type=urn%3Aietf%3Aparams%3Aoauth%3Agrant-type%3Ajwt-bearer');
    expect(calls[1].url).toBe(`https://fcm.googleapis.com/v1/projects/${SA.project_id}/messages:send`);
    expect(calls[1].headers.authorization).toBe('Bearer ya29.tok-1');
    expect(JSON.parse(calls[1].body)).toEqual(fcmPayload(FCM_TOKEN, alert()));

    // Still valid 58 minutes later -> reuses cached token (no new OAuth2 exchange).
    now += 58 * 60_000;
    expect(await fcm.send(FCM_TOKEN, alert())).toEqual({ ok: true });
    expect(calls).toHaveLength(3);
    expect(calls[2].headers.authorization).toBe('Bearer ya29.tok-1');

    // Within 60 s of expiry (59 minutes total) -> refreshes access token.
    now += 60_000;
    expect(await fcm.send(FCM_TOKEN, alert())).toEqual({ ok: true });
    expect(calls).toHaveLength(5);
    expect(calls[3].url).toBe(FCM_TOKEN_URL);
    expect(calls[4].headers.authorization).toBe('Bearer ya29.tok-2');
  });

  it('deduplicates concurrent OAuth2 token exchanges and retries once on HTTP 401', async () => {
    let tokenCalls = 0;
    let sendCalls = 0;
    const fakeFetch: FcmFetch = async (url) => {
      if (url === FCM_TOKEN_URL) {
        tokenCalls++;
        return jsonResponse(200, { access_token: `ya29.t${tokenCalls}`, expires_in: 3600 });
      }
      sendCalls++;
      if (sendCalls === 3) return jsonResponse(401, { error: { code: 401, status: 'UNAUTHENTICATED', message: 'Invalid credentials' } });
      return jsonResponse(200, { name: 'ok' });
    };
    const fcm = new Fcm(config(), { fetch: fakeFetch });
    const [r1, r2] = await Promise.all([fcm.send(FCM_TOKEN, alert()), fcm.send(FCM_TOKEN, alert())]);
    expect([r1, r2]).toEqual([{ ok: true }, { ok: true }]);
    expect(tokenCalls).toBe(1);

    // 3rd send gets 401 -> clears cached token, fetches a fresh one, retries once -> succeeds.
    expect(await fcm.send(FCM_TOKEN, alert())).toEqual({ ok: true });
    expect(tokenCalls).toBe(2);
    expect(sendCalls).toBe(4);
  });

  it('marks UNREGISTERED and invalid-token INVALID_ARGUMENT as permanent (gone: true)', async () => {
    const responses = [
      jsonResponse(404, {
        error: {
          code: 404,
          message: 'Requested entity was not found.',
          status: 'NOT_FOUND',
          details: [{ '@type': 'type.googleapis.com/google.firebase.fcm.v1.FcmError', errorCode: 'UNREGISTERED' }],
        },
      }),
      jsonResponse(400, {
        error: {
          code: 400,
          message: 'The registration token is not a valid FCM registration token',
          status: 'INVALID_ARGUMENT',
          details: [{ '@type': 'type.googleapis.com/google.firebase.fcm.v1.FcmError', errorCode: 'INVALID_ARGUMENT' }],
        },
      }),
      jsonResponse(400, {
        error: {
          code: 400,
          message: 'Invalid argument',
          status: 'INVALID_ARGUMENT',
          details: [{ '@type': 'type.googleapis.com/google.rpc.BadRequest', fieldViolations: [{ field: 'message.token', description: 'bad token' }] }],
        },
      }),
    ];
    let i = 0;
    const fakeFetch: FcmFetch = async (url) => {
      if (url === FCM_TOKEN_URL) return jsonResponse(200, { access_token: 'ya29.ok', expires_in: 3600 });
      return responses[i++];
    };
    const fcm = new Fcm(config(), { fetch: fakeFetch });
    expect(await fcm.send(FCM_TOKEN, alert())).toMatchObject({ ok: false, gone: true });
    expect(await fcm.send(FCM_TOKEN, alert())).toMatchObject({ ok: false, gone: true });
    expect(await fcm.send(FCM_TOKEN, alert())).toMatchObject({ ok: false, gone: true });
  });

  it('treats non-token INVALID_ARGUMENT, quota/5xx, OAuth failures and network errors as transient (gone: false)', async () => {
    expect(
      classifyFcmError(400, {
        error: { code: 400, status: 'INVALID_ARGUMENT', message: 'Invalid JSON payload received: android.ttl' },
      }).gone,
    ).toBe(false);

    const outcomes: Array<Response | Error> = [
      jsonResponse(429, { error: { code: 429, status: 'RESOURCE_EXHAUSTED', details: [{ errorCode: 'QUOTA_EXCEEDED' }] } }),
      jsonResponse(503, { error: { code: 503, status: 'UNAVAILABLE', message: 'Backend unavailable' } }),
      new Error('ECONNRESET'),
    ];
    let i = 0;
    const fakeFetch: FcmFetch = async (url) => {
      if (url === FCM_TOKEN_URL) return jsonResponse(200, { access_token: 'ya29.ok', expires_in: 3600 });
      const next = outcomes[i++];
      if (next instanceof Error) throw next;
      return next;
    };
    const fcm = new Fcm(config(), { fetch: fakeFetch });
    expect(await fcm.send(FCM_TOKEN, alert())).toMatchObject({ ok: false, gone: false });
    expect(await fcm.send(FCM_TOKEN, alert())).toMatchObject({ ok: false, gone: false });
    expect(await fcm.send(FCM_TOKEN, alert())).toMatchObject({ ok: false, gone: false });

    const brokenAuth = new Fcm(config(), {
      fetch: async () => jsonResponse(400, { error: 'invalid_grant', error_description: 'Invalid JWT Signature.' }),
    });
    expect(await brokenAuth.send(FCM_TOKEN, alert())).toEqual({
      ok: false,
      gone: false,
      error: 'FCM auth failed: OAuth2 token exchange failed: Invalid JWT Signature.',
    });
  });
});
