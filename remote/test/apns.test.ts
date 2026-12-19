import { generateKeyPairSync, verify } from 'node:crypto';
import { mkdtempSync, readFileSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:http2';
import type { AddressInfo } from 'node:net';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { describe, expect, it } from 'vitest';
import type { AlertText } from '../lib/alerts';
import { Apns, apnsJwt, apnsPayload, PAYLOAD_MAX, http2Transport, loadApnsConfig, type ApnsResponse, type ApnsTransport } from '../lib/apns';
import { MAX_DEVICES, PushStore, Pusher } from '../lib/push';

const { privateKey, publicKey } = generateKeyPairSync('ec', { namedCurve: 'P-256' });
const PEM = privateKey.export({ type: 'pkcs8', format: 'pem' }) as string;
const ENV = { APNS_KEY: PEM, APNS_KEY_ID: 'ABC123DEFG', APNS_TEAM_ID: 'TEAM123456' };
const config = () => loadApnsConfig(ENV)!;
const TOKEN = 'a'.repeat(64);
const TOKEN2 = 'b'.repeat(64);

const text = (over: Partial<AlertText> = {}): AlertText => ({
  title: 'Claude Code · Permission needed',
  subtitle: 'Main › repo',
  body: 'Fix tests\nBash: rm -rf build',
  urgent: true,
  url: 'splitgrid://session?producer=p&session=s',
  producerId: 'p',
  sessionId: 's',
  thread: '0123456789abcdef0123456789abcdef',
  group: 'Main',
  ...over,
});

/** A transport that answers from a list (by call) and records what was sent. */
function fake(answers: (ApnsResponse | Error)[]) {
  const calls: { origin: string; path: string; headers: Record<string, string>; body: string }[] = [];
  const t: ApnsTransport = async (origin, path, headers, body) => {
    calls.push({ origin, path, headers, body });
    const a = answers[Math.min(calls.length - 1, answers.length - 1)];
    if (a instanceof Error) throw a;
    return a;
  };
  return { t, calls };
}

describe('loadApnsConfig', () => {
  it('is off without settings and strict with some', () => {
    expect(loadApnsConfig({})).toBeNull();
    expect(() => loadApnsConfig({ APNS_KEY_ID: 'ABC123DEFG' })).toThrow(/APNS_KEY_FILE, APNS_TEAM_ID/);
    expect(() => loadApnsConfig({ ...ENV, APNS_TEAM_ID: 'short' })).toThrow(/10 letters/);
    expect(() => loadApnsConfig({ ...ENV, APNS_KEY: 'nonsense' })).toThrow(/not a .p8/);
    const rsa = generateKeyPairSync('rsa', { modulusLength: 1024 }).privateKey.export({ type: 'pkcs8', format: 'pem' }) as string;
    expect(() => loadApnsConfig({ ...ENV, APNS_KEY: rsa })).toThrow(/not an EC/);
  });

  it('reads the key from a file, with the default topic', () => {
    const file = join(mkdtempSync(join(tmpdir(), 'apns-')), 'AuthKey.p8');
    writeFileSync(file, PEM);
    const c = loadApnsConfig({ APNS_KEY_FILE: file, APNS_KEY_ID: ENV.APNS_KEY_ID, APNS_TEAM_ID: ENV.APNS_TEAM_ID })!;
    expect(c.topic).toBe('dev.splitgrid.remote');
    expect(loadApnsConfig({ ...ENV, APNS_TOPIC: 'x.y' })!.topic).toBe('x.y');
  });
});

describe('apnsJwt', () => {
  it('is an ES256 token Apple can verify', () => {
    const jwt = apnsJwt(config(), 1_700_000_000);
    const [h, c, sig] = jwt.split('.');
    expect(JSON.parse(Buffer.from(h, 'base64url').toString())).toEqual({ alg: 'ES256', kid: 'ABC123DEFG' });
    expect(JSON.parse(Buffer.from(c, 'base64url').toString())).toEqual({ iss: 'TEAM123456', iat: 1_700_000_000 });
    const raw = Buffer.from(sig, 'base64url');
    expect(raw.length).toBe(64);
    expect(verify('sha256', Buffer.from(`${h}.${c}`), { key: publicKey, dsaEncoding: 'ieee-p1363' }, raw)).toBe(true);
  });
});

describe('apnsPayload', () => {
  it('carries the alert, the thread and the session the app opens', () => {
    expect(apnsPayload(text())).toEqual({
      aps: {
        alert: { title: 'Claude Code · Permission needed', subtitle: 'Main › repo', body: 'Fix tests\nBash: rm -rf build' },
        sound: 'default',
        'thread-id': '0123456789abcdef0123456789abcdef',
        'interruption-level': 'time-sensitive',
      },
      producerId: 'p',
      sessionId: 's',
    });
    const quiet = apnsPayload(text({ urgent: false, subtitle: '' })) as { aps: { alert: object; 'interruption-level': string } };
    expect(quiet.aps['interruption-level']).toBe('active');
    expect(quiet.aps.alert).not.toHaveProperty('subtitle');
  });

  it('fits in 4 KB whatever the text, clipping the body by bytes', () => {
    const plain = text({ body: 'ж'.repeat(1200), title: 'x'.repeat(100), subtitle: 'y'.repeat(200) });
    expect((apnsPayload(plain) as { aps: { alert: { body: string } } }).aps.alert.body).toBe(plain.body);
    const big = text({ body: '😀'.repeat(1200), producerId: 'p'.repeat(512), sessionId: 's'.repeat(512), subtitle: '漢'.repeat(200) });
    const p = apnsPayload(big) as { aps: { alert: { body: string } } };
    expect(Buffer.byteLength(JSON.stringify(p))).toBeLessThanOrEqual(PAYLOAD_MAX);
    expect(p.aps.alert.body.endsWith('😀…')).toBe(true);
    expect(p.aps.alert.body.length).toBeGreaterThan(400);
  });
});

describe('Apns.send', () => {
  it('posts to the environment the app named, with the headers APNs wants', async () => {
    const f = fake([{ status: 200 }]);
    const apns = new Apns(config(), f.t, () => 1_700_000_000_000);
    expect(await apns.send(TOKEN, 'sandbox', text())).toEqual({ ok: true, env: 'sandbox' });
    expect(f.calls).toHaveLength(1);
    const c = f.calls[0];
    expect(c.origin).toBe('https://api.sandbox.push.apple.com');
    expect(c.path).toBe(`/3/device/${TOKEN}`);
    expect(c.headers).toMatchObject({
      'apns-topic': 'dev.splitgrid.remote',
      'apns-push-type': 'alert',
      'apns-priority': '10',
      'apns-collapse-id': '0123456789abcdef0123456789abcdef',
      'apns-expiration': String(1_700_000_000 + 86400),
    });
    expect(c.headers.authorization).toMatch(/^bearer [\w-]+\.[\w-]+\.[\w-]+$/);
    expect(JSON.parse(c.body).sessionId).toBe('s');
  });

  it('tries the other environment on BadDeviceToken and says which took it', async () => {
    const f = fake([{ status: 400, reason: 'BadDeviceToken' }, { status: 200 }]);
    expect(await new Apns(config(), f.t).send(TOKEN, 'production', text())).toEqual({ ok: true, env: 'sandbox' });
    expect(f.calls.map((c) => c.origin)).toEqual(['https://api.push.apple.com', 'https://api.sandbox.push.apple.com']);
  });

  it('calls a token gone when no environment knows it, or the app was removed', async () => {
    const bad = fake([{ status: 400, reason: 'BadDeviceToken' }]);
    expect(await new Apns(config(), bad.t).send(TOKEN, 'production', text())).toMatchObject({ ok: false, gone: true });
    expect(bad.calls).toHaveLength(2);
    const removed = fake([{ status: 410, reason: 'Unregistered' }]);
    expect(await new Apns(config(), removed.t).send(TOKEN, 'production', text())).toMatchObject({ ok: false, gone: true });
    expect(removed.calls).toHaveLength(1);
  });

  it('keeps the token on other errors', async () => {
    const busy = fake([{ status: 429, reason: 'TooManyRequests' }]);
    expect(await new Apns(config(), busy.t).send(TOKEN, 'production', text())).toEqual({
      ok: false,
      gone: false,
      error: 'APNs refused the push: TooManyRequests',
    });
    const down = fake([new Error('ECONNRESET')]);
    expect(await new Apns(config(), down.t).send(TOKEN, 'production', text())).toMatchObject({ ok: false, gone: false });
  });

  it('reuses the provider token for 50 minutes, and makes a new one when APNs calls it expired', async () => {
    let now = 1_700_000_000_000;
    const f = fake([{ status: 200 }, { status: 200 }, { status: 403, reason: 'ExpiredProviderToken' }, { status: 200 }]);
    const apns = new Apns(config(), f.t, () => now);
    const auth = () => f.calls[f.calls.length - 1].headers.authorization;
    await apns.send(TOKEN, 'production', text());
    const first = auth();
    now += 49 * 60_000;
    await apns.send(TOKEN, 'production', text());
    expect(auth()).toBe(first);
    await apns.send(TOKEN, 'production', text());
    expect(auth()).toBe(first);
    now += 1000;
    await apns.send(TOKEN, 'production', text());
    expect(auth()).not.toBe(first);
  });
});

describe('http2Transport', () => {
  it('posts over HTTP/2 and reads the reason', async () => {
    const seen: { path: string; topic: string; body: string }[] = [];
    const server = createServer((req, res) => {
      let body = '';
      req.on('data', (c) => (body += c));
      req.on('end', () => {
        seen.push({ path: String(req.headers[':path']), topic: String(req.headers['apns-topic']), body });
        if (seen.length === 1) return res.writeHead(200).end();
        res.writeHead(410, { 'content-type': 'application/json' }).end(JSON.stringify({ reason: 'Unregistered' }));
      });
    });
    await new Promise<void>((r) => server.listen(0, '127.0.0.1', r));
    const origin = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;
    const t = http2Transport(5000);
    try {
      expect(await t(origin, `/3/device/${TOKEN}`, { 'apns-topic': 'x' }, '{"a":1}')).toEqual({ status: 200, reason: undefined });
      expect(await t(origin, `/3/device/${TOKEN}`, { 'apns-topic': 'x' }, '{}')).toEqual({ status: 410, reason: 'Unregistered' });
      expect(seen[0]).toEqual({ path: `/3/device/${TOKEN}`, topic: 'x', body: '{"a":1}' });
    } finally {
      t.close();
      await new Promise((r) => server.close(r));
    }
  });

  it('fails, not hangs, when nothing answers', async () => {
    const t = http2Transport(500);
    await expect(t('http://127.0.0.1:1', '/3/device/x', {}, '{}')).rejects.toThrow();
    t.close();
  });
});

describe('PushStore devices', () => {
  const file = () => join(mkdtempSync(join(tmpdir(), 'push-')), 'push.json');

  it('reads a file from before native pushes', () => {
    const f = file();
    writeFileSync(f, JSON.stringify({ users: { u1: { key: 'AbCdEfGhIjKlMnOpQrStUv' } } }));
    const s = new PushStore(f);
    expect(s.get('u1')?.key).toBe('AbCdEfGhIjKlMnOpQrStUv');
    expect(s.devices('u1')).toEqual([]);
    s.addDevice('u1', TOKEN, 'sandbox', 5);
    const saved = JSON.parse(readFileSync(f, 'utf8'));
    expect(saved).toEqual({ users: { u1: { key: 'AbCdEfGhIjKlMnOpQrStUv' } }, devices: { u1: [{ token: TOKEN, env: 'sandbox', at: 5 }] } });
    expect(new PushStore(f).devices('u1')).toEqual([{ token: TOKEN, env: 'sandbox', at: 5 }]);
  });

  it('skips broken entries', () => {
    const f = file();
    writeFileSync(f, JSON.stringify({ devices: { u1: [{ token: 'zz', env: 'sandbox', at: 1 }, { token: TOKEN, env: 'prod', at: 1 }], u2: 'x' } }));
    const s = new PushStore(f);
    expect(s.devices('u1')).toEqual([]);
    expect(s.devices('u2')).toEqual([]);
  });

  it('moves a token to the user who registered it last, and keeps one entry per token', () => {
    const s = new PushStore(null);
    s.addDevice('u1', TOKEN, 'production', 1);
    s.addDevice('u1', TOKEN, 'production', 2);
    expect(s.devices('u1')).toEqual([{ token: TOKEN, env: 'production', at: 2 }]);
    s.addDevice('u2', TOKEN, 'production', 3);
    expect(s.devices('u1')).toEqual([]);
    expect(s.devices('u2')).toHaveLength(1);
    expect(s.removeDevice('u1', TOKEN)).toBe(false);
    expect(s.removeDevice('u2', TOKEN)).toBe(true);
    expect(s.devices('u2')).toEqual([]);
  });

  it('keeps the newest phones only', () => {
    const s = new PushStore(null);
    for (let i = 0; i < MAX_DEVICES + 2; i++) s.addDevice('u', i.toString(16).padStart(64, '0'), 'production', i);
    const list = s.devices('u');
    expect(list).toHaveLength(MAX_DEVICES);
    expect(list[0].at).toBe(2);
  });
});

describe('Pusher with native devices', () => {
  const BARK = { key: 'AbCdEfGhIjKlMnOpQrStUv' };
  const barkFetch = () => {
    const sent: unknown[] = [];
    const f = (async (_u: string, init: RequestInit) => {
      sent.push(JSON.parse(String(init.body)));
      return new Response('{"code":200}', { status: 200 });
    }) as unknown as typeof fetch;
    return { f, sent };
  };

  it('pushes natively instead of Bark once a phone is registered, and Bark otherwise', async () => {
    const store = new PushStore(null);
    store.set('u', BARK);
    const b = barkFetch();
    const f = fake([{ status: 200 }]);
    const p = new Pusher(store, { fetch: b.f, apns: new Apns(config(), f.t) });
    expect(p.route('u')).toBe('bark');
    await p.notify('u', text());
    expect(b.sent).toHaveLength(1);
    store.addDevice('u', TOKEN, 'production', 1);
    expect(p.route('u')).toBe('native');
    expect(await p.notify('u', text())).toEqual({ ok: true });
    expect(b.sent).toHaveLength(1);
    expect(f.calls).toHaveLength(1);
  });

  it('leaves the phones alone while the relay has no APNs key', async () => {
    const store = new PushStore(null);
    store.addDevice('u', TOKEN, 'production', 1);
    const p = new Pusher(store, {});
    expect(p.route('u')).toBeNull();
    expect(await p.notify('u', text())).toEqual({ ok: false, error: 'not set up' });
    expect(await p.sendNative('u', text())).toEqual({ ok: false, error: 'This relay has no APNs key.' });
  });

  it('forgets dead tokens, remembers the environment that worked, and is ok if any phone took it', async () => {
    const store = new PushStore(null);
    store.addDevice('u', TOKEN, 'production', 1);
    store.addDevice('u', TOKEN2, 'production', 2);
    const t: ApnsTransport = async (origin, path) => {
      if (path.endsWith(TOKEN)) return { status: 410, reason: 'Unregistered' };
      return origin.includes('sandbox') ? { status: 200 } : { status: 400, reason: 'BadDeviceToken' };
    };
    const logs: string[] = [];
    const p = new Pusher(store, { apns: new Apns(config(), t), log: (m) => logs.push(m) });
    expect(await p.sendNative('u', text())).toEqual({ ok: true });
    expect(store.devices('u')).toEqual([{ token: TOKEN2, env: 'sandbox', at: 2 }]);
    expect(logs.join('\n')).toContain('…aaaaaa');
    expect(logs.join('\n')).not.toContain(TOKEN);
  });

  it('shares the rate limit with Bark', async () => {
    const store = new PushStore(null);
    store.addDevice('u', TOKEN, 'production', 1);
    const f = fake([{ status: 200 }]);
    const p = new Pusher(store, { apns: new Apns(config(), f.t), rateLimit: { count: 2, windowMs: 60_000 } });
    await p.notify('u', text());
    await p.notify('u', text());
    expect(await p.notify('u', text())).toEqual({ ok: false, error: 'rate limited' });
    expect(f.calls).toHaveLength(2);
  });
});
