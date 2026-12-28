import { generateKeyPairSync } from 'node:crypto';
import { mkdtempSync, readFileSync, statSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { describe, expect, it } from 'vitest';
import { alertText, BODY_MAX } from '../lib/alerts';
import { Apns, loadApnsConfig, type ApnsTransport } from '../lib/apns';
import { Fcm, FCM_TOKEN_URL, loadFcmConfig, type FcmFetch } from '../lib/fcm';
import { parseProducerMsg, type Alert } from '../lib/protocol';
import { applyMuteRequest, MAX_DEVICES, MAX_MUTES, PushStore, Pusher } from '../lib/push';
import { Relay, type Conn } from '../lib/relay';

const alert = (over: Partial<Alert> = {}): Alert => ({
  t: 'alert',
  sessionId: 's1',
  workspaceId: 'w',
  kind: 'question',
  title: 'Claude Code · Question',
  subtitle: 'Main › splitgrid-rs',
  body: 'Which?',
  ...over,
});

describe('alertText', () => {
  it('takes the text the window wrote and adds how it is delivered', () => {
    const t = alertText(alert({ kind: 'permission', title: 'Claude Code · Permission needed', body: 'Fix CI\nBash: rm -rf build' }), 'dev:env 1');
    expect(t).toEqual({
      title: 'Claude Code · Permission needed',
      subtitle: 'Main › splitgrid-rs',
      body: 'Fix CI\nBash: rm -rf build',
      urgent: true,
      producerId: 'dev:env 1',
      workspaceId: 'w',
      sessionId: 's1',
      kind: 'permission',
      thread: t.thread,
    });
    expect(t.thread).toMatch(/^[0-9a-f]{32}$/);
    expect(alertText(alert({ sessionId: 's2' }), 'dev:env 1').thread, 'one thread per session').not.toBe(t.thread);
  });

  it('is urgent only for a permission or a question', () => {
    expect(alertText(alert({ kind: 'finished' }), 'p').urgent).toBe(false);
    expect(alertText(alert({ kind: 'waiting' }), 'p').urgent).toBe(false);
    expect(alertText(alert({ kind: 'question' }), 'p').urgent).toBe(true);
  });

  it('a frame with too long a text is clipped, not refused', () => {
    const r = parseProducerMsg(JSON.stringify({ ...alert(), body: 'x'.repeat(5000), title: 't'.repeat(300) }));
    expect(r.ok).toBe(true);
    const a = (r as { msg: Alert }).msg;
    expect(a.body.length).toBeLessThanOrEqual(BODY_MAX);
    expect(a.body.endsWith('…')).toBe(true);
    expect(a.title.length).toBeLessThanOrEqual(200);
    expect(parseProducerMsg(JSON.stringify({ ...alert(), kind: 'dance' })).ok).toBe(false);
  });
});

describe('push settings file', () => {
  it('is private, and an old file\'s Bark keys are erased from it at once', () => {
    const file = join(mkdtempSync(join(tmpdir(), 'push-')), 'push.json');
    const TOKEN = 'a'.repeat(64);
    writeFileSync(file, JSON.stringify({ users: { user_a: { key: 'AbCdEfGhIjKlMnOpQrStUv', encryptionKey: 'k'.repeat(32) } }, devices: { user_a: [{ token: TOKEN, env: 'production', at: 1 }] } }));
    const logs: string[] = [];
    const s = new PushStore(file, (m) => logs.push(m));
    expect(s.devices('user_a')).toEqual([{ token: TOKEN, env: 'production', at: 1 }]);
    const saved = readFileSync(file, 'utf8');
    expect(saved).not.toContain('AbCdEfGhIjKlMnOpQrStUv');
    expect(JSON.parse(saved)).toEqual({ devices: { user_a: [{ token: TOKEN, env: 'production', at: 1 }] } });
    expect(statSync(file).mode & 0o777).toBe(0o600);
    expect(logs).toEqual(['push settings: Bark keys removed']);
    // Written once: a file without them is left as it is.
    new PushStore(file, (m) => logs.push(m));
    expect(logs).toHaveLength(1);
  });
});

describe('mutes', () => {
  it('mutes a workspace or a session per user, kept across restarts', () => {
    const file = join(mkdtempSync(join(tmpdir(), 'push-')), 'push.json');
    const a = new PushStore(file);
    expect(a.setMuted('user_a', 'workspace', 'dev:env', 'w1', true)).toBe(true);
    expect(a.setMuted('user_a', 'session', 'dev:env', 's9', true)).toBe(true);
    expect(a.isMuted('user_a', 'dev:env', 'w1', 's1')).toBe(true);
    expect(a.isMuted('user_a', 'dev:env', 'w2', 's9')).toBe(true);
    expect(a.isMuted('user_a', 'dev:env', 'w2', 's1')).toBe(false);
    expect(a.isMuted('user_a', 'other:env', 'w1', 's9'), 'another window').toBe(false);
    expect(a.isMuted('user_b', 'dev:env', 'w1', 's9'), 'another user').toBe(false);
    const b = new PushStore(file);
    expect(b.mutes('user_a')).toEqual({ all: false, workspaces: [{ producerId: 'dev:env', workspaceId: 'w1' }], sessions: [{ producerId: 'dev:env', sessionId: 's9' }] });
    b.setMuted('user_a', 'workspace', 'dev:env', 'w1', false);
    b.setMuted('user_a', 'session', 'dev:env', 's9', false);
    expect(new PushStore(file).mutes('user_a')).toEqual({ all: false, workspaces: [], sessions: [] });
    expect(JSON.parse(readFileSync(file, 'utf8')).mutes).toBeUndefined();
  });

  it('mutes all notifications per user, persists across restarts, and cleans up when unmuted', () => {
    const file = join(mkdtempSync(join(tmpdir(), 'push-')), 'push.json');
    const a = new PushStore(file);
    expect(a.mutes('user_a')).toEqual({ all: false, workspaces: [], sessions: [] });
    a.setMuteAll('user_a', true);
    expect(a.mutes('user_a')).toEqual({ all: true, workspaces: [], sessions: [] });
    expect(a.isMuted('user_a', 'any:prod', 'any-ws', 'any-sess')).toBe(true);
    expect(a.isMuted('user_b', 'any:prod', 'any-ws', 'any-sess')).toBe(false);

    // Persisted on disk even with no workspace/session mutes.
    const raw = JSON.parse(readFileSync(file, 'utf8')) as { mutes?: Record<string, unknown> };
    expect(raw.mutes?.user_a).toEqual({ all: true, workspaces: [], sessions: [] });
    const reloaded = new PushStore(file);
    expect(reloaded.mutes('user_a')).toEqual({ all: true, workspaces: [], sessions: [] });
    expect(reloaded.isMuted('user_a', 'p', 'w', 's')).toBe(true);

    // Unmuting a workspace/session keeps `all: true`.
    reloaded.setMuted('user_a', 'workspace', 'p', 'w1', true);
    reloaded.setMuted('user_a', 'workspace', 'p', 'w1', false);
    expect(reloaded.mutes('user_a')).toEqual({ all: true, workspaces: [], sessions: [] });
    expect(reloaded.isMuted('user_a', 'p', 'w2', 's2')).toBe(true);

    // Unmuting all removes the empty mutes entry from disk.
    reloaded.setMuteAll('user_a', false);
    expect(new PushStore(file).mutes('user_a')).toEqual({ all: false, workspaces: [], sessions: [] });
    expect(reloaded.isMuted('user_a', 'p', 'w2', 's2')).toBe(false);
    expect(JSON.parse(readFileSync(file, 'utf8')).mutes).toBeUndefined();
  });

  it('loads legacy push.json mutes without an all field as all: false', () => {
    const file = join(mkdtempSync(join(tmpdir(), 'push-')), 'push.json');
    writeFileSync(
      file,
      JSON.stringify({
        devices: {},
        mutes: {
          user_a: {
            workspaces: [{ producerId: 'dev:env', workspaceId: 'w1' }],
            sessions: [{ producerId: 'dev:env', sessionId: 's1' }],
          },
          user_b: {
            all: true,
          },
        },
      }),
    );
    const s = new PushStore(file);
    expect(s.mutes('user_a')).toEqual({
      all: false,
      workspaces: [{ producerId: 'dev:env', workspaceId: 'w1' }],
      sessions: [{ producerId: 'dev:env', sessionId: 's1' }],
    });
    expect(s.isMuted('user_a', 'dev:env', 'w1', 'other')).toBe(true);
    expect(s.isMuted('user_a', 'dev:env', 'w2', 'other')).toBe(false);
    expect(s.mutes('user_b')).toEqual({ all: true, workspaces: [], sessions: [] });
    expect(s.isMuted('user_b', 'dev:env', 'w2', 'other')).toBe(true);
  });

  it('handles PUT /api/push/mute requests for all, workspace, and session and broadcasts updates', () => {
    const store = new PushStore(null);
    const relay = new Relay({ getMutes: (u) => store.mutes(u) });
    const mkConn = () => {
      const sent: unknown[] = [];
      const conn: Conn = { send: (d) => void sent.push(JSON.parse(d)), close: () => {} };
      return { conn, take: () => sent.splice(0) };
    };
    const pConn = mkConn();
    const pLink = relay.connectProducer('user_a', pConn.conn);
    pLink.onMessage(JSON.stringify({ t: 'hello', v: 2, producerId: 'd1:e1', deviceId: 'd1', deviceName: 'Mac', envId: 'e1', envName: 'Main', control: true }));
    const vConn = mkConn();
    relay.connectViewer('user_a', vConn.conn);
    pConn.take();
    vConn.take();

    const r1 = applyMuteRequest(store, 'user_a', { kind: 'all', muted: true });
    expect(r1).toEqual({ ok: true, mutes: { all: true, workspaces: [], sessions: [] } });
    if (r1.ok) relay.broadcastMutes('user_a', r1.mutes);
    expect(vConn.take()).toEqual([{ t: 'mutes', all: true, workspaces: [], sessions: [] }]);
    expect(pConn.take()).toEqual([{ t: 'mutes', all: true, workspaces: [], sessions: [] }]);

    const r2 = applyMuteRequest(store, 'user_a', { kind: 'workspace', producerId: 'd1:e1', id: 'ws1', muted: true });
    expect(r2).toEqual({ ok: true, mutes: { all: true, workspaces: [{ producerId: 'd1:e1', workspaceId: 'ws1' }], sessions: [] } });
    if (r2.ok) relay.broadcastMutes('user_a', r2.mutes);
    expect(vConn.take()).toEqual([{ t: 'mutes', all: true, workspaces: [{ producerId: 'd1:e1', workspaceId: 'ws1' }], sessions: [] }]);
    expect(pConn.take()).toEqual([{ t: 'mutes', all: true, workspaces: [{ producerId: 'd1:e1', workspaceId: 'ws1' }], sessions: [] }]);

    const r3 = applyMuteRequest(store, 'user_a', { kind: 'all', muted: false });
    expect(r3).toEqual({ ok: true, mutes: { all: false, workspaces: [{ producerId: 'd1:e1', workspaceId: 'ws1' }], sessions: [] } });
    expect(applyMuteRequest(store, 'user_a', { kind: 'bogus', muted: true })).toMatchObject({ ok: false, status: 400 });
    expect(applyMuteRequest(store, 'user_a', { kind: 'workspace', producerId: '', id: 'ws1', muted: true })).toMatchObject({ ok: false, status: 400 });
  });

  it('refuses ids that cannot be one and keeps at most MAX_MUTES of a kind', () => {
    const s = new PushStore(null);
    expect(s.setMuted('u', 'session', '', 's', true)).toBe(false);
    expect(s.setMuted('u', 'session', 'p', 'a\nb', true)).toBe(false);
    expect(s.setMuted('u', 'session', 'p', 'x'.repeat(513), true)).toBe(false);
    expect(s.setMuted('u', 'session', 'p', 42, true)).toBe(false);
    for (let i = 0; i <= MAX_MUTES; i++) s.setMuted('u', 'session', 'p', `s${i}`, true);
    expect(s.mutes('u').sessions).toHaveLength(MAX_MUTES);
    expect(s.isMuted('u', 'p', 'w', 's0'), 'the oldest went').toBe(false);
    expect(s.isMuted('u', 'p', 'w', `s${MAX_MUTES}`)).toBe(true);
  });
});

describe('mixed APNs and FCM devices', () => {
  const APNS_TOKEN = 'a'.repeat(64);
  const FCM_TOKEN = 'fcmDeviceToken_AbCdEf0123456789:APA91bHun4MxP5egoKMwt2KZFBa';
  const FCM_TOKEN_2 = 'fcmDeviceToken_ZzYyXx9876543210:APA91bSecondDeviceTokenHere';

  const apnsConfig = () => {
    const pem = generateKeyPairSync('ec', { namedCurve: 'P-256' }).privateKey.export({ type: 'pkcs8', format: 'pem' }) as string;
    return loadApnsConfig({ APNS_KEY: pem, APNS_KEY_ID: 'ABC123DEFG', APNS_TEAM_ID: 'TEAM123456' })!;
  };
  const fcmConfig = () => {
    const pem = generateKeyPairSync('rsa', { modulusLength: 2048 }).privateKey.export({ type: 'pkcs8', format: 'pem' }) as string;
    return loadFcmConfig({
      FCM_SERVICE_ACCOUNT_JSON: JSON.stringify({
        project_id: 'splitgrid-test',
        client_email: 'fcm@splitgrid-test.iam.gserviceaccount.com',
        private_key: pem,
      }),
    })!;
  };

  it('loads legacy JSON without platform as APNs, persists mixed APNs + FCM devices, and skips invalid entries', () => {
    const file = join(mkdtempSync(join(tmpdir(), 'push-')), 'push.json');
    writeFileSync(
      file,
      JSON.stringify({
        devices: {
          u1: [
            { token: APNS_TOKEN, env: 'production', at: 1 },
            { platform: 'fcm', token: FCM_TOKEN, at: 2 },
            { platform: 'fcm', token: 'too-short', at: 3 },
            { platform: 'fcm', token: 'has whitespace in token 12345', at: 4 },
            { platform: 'web', token: FCM_TOKEN_2, at: 5 },
          ],
        },
      }),
    );
    const s = new PushStore(file);
    expect(s.devices('u1')).toEqual([
      { token: APNS_TOKEN, env: 'production', at: 1 },
      { platform: 'fcm', token: FCM_TOKEN, at: 2 },
    ]);
    s.addDevice('u1', { platform: 'fcm', token: FCM_TOKEN_2, at: 6 });
    const reloaded = new PushStore(file);
    expect(reloaded.devices('u1')).toEqual([
      { token: APNS_TOKEN, env: 'production', at: 1 },
      { platform: 'fcm', token: FCM_TOKEN, at: 2 },
      { platform: 'fcm', token: FCM_TOKEN_2, at: 6 },
    ]);
  });

  it('deduplicates by (platform, token), transfers across users, and enforces MAX_DEVICES across platforms', () => {
    const s = new PushStore(null);
    s.addDevice('u1', APNS_TOKEN, 'production', 1);
    s.addDevice('u1', { platform: 'fcm', token: APNS_TOKEN, at: 2 });
    expect(s.devices('u1')).toHaveLength(2);
    // Re-registering the same FCM token updates it without touching the APNs entry.
    s.addDevice('u1', { platform: 'fcm', token: APNS_TOKEN, at: 3 });
    expect(s.devices('u1')).toEqual([
      { token: APNS_TOKEN, env: 'production', at: 1 },
      { platform: 'fcm', token: APNS_TOKEN, at: 3 },
    ]);
    // Moving the FCM token to another user leaves u1's APNs device intact.
    s.addDevice('u2', { platform: 'fcm', token: APNS_TOKEN, at: 4 });
    expect(s.devices('u1')).toEqual([{ token: APNS_TOKEN, env: 'production', at: 1 }]);
    expect(s.devices('u2')).toEqual([{ platform: 'fcm', token: APNS_TOKEN, at: 4 }]);
    expect(s.removeDevice('u2', APNS_TOKEN, 'apns')).toBe(false);
    expect(s.removeDevice('u2', APNS_TOKEN, 'fcm')).toBe(true);
    expect(s.devices('u2')).toEqual([]);

    for (let i = 0; i < MAX_DEVICES + 2; i++) {
      if (i % 2 === 0) s.addDevice('u3', i.toString(16).padStart(64, '0'), 'production', i);
      else s.addDevice('u3', { platform: 'fcm', token: `fcm-token-index-${String(i).padStart(10, '0')}`, at: i });
    }
    expect(s.devices('u3')).toHaveLength(MAX_DEVICES);
    expect(s.devices('u3')[0].at).toBe(2);
  });

  it('routes independently: APNs-only, FCM-only, and both configured with per-platform dead-token pruning', async () => {
    const t = alertText(alert(), 'dev1:env1');

    // Only FCM configured: skips APNs device, delivers to FCM device.
    const fcmSent: string[] = [];
    const fcmFetch: FcmFetch = async (url, init) => {
      if (url === FCM_TOKEN_URL) return new Response(JSON.stringify({ access_token: 'ya29.a', expires_in: 3600 }), { status: 200 });
      const body = JSON.parse(String(init?.body)) as { message: { token: string } };
      fcmSent.push(body.message.token);
      if (body.message.token === FCM_TOKEN_2) {
        return new Response(
          JSON.stringify({ error: { code: 404, status: 'NOT_FOUND', details: [{ errorCode: 'UNREGISTERED' }] } }),
          { status: 404 },
        );
      }
      return new Response(JSON.stringify({ name: 'ok' }), { status: 200 });
    };

    const store1 = new PushStore(null);
    store1.addDevice('u', APNS_TOKEN, 'production', 1);
    const fcmOnly = new Pusher(store1, { fcm: new Fcm(fcmConfig(), { fetch: fcmFetch }) });
    expect(fcmOnly.route('u')).toBeNull();
    expect(await fcmOnly.sendNative('u', t)).toEqual({ ok: false, error: 'This relay has no APNs key.' });

    store1.addDevice('u', { platform: 'fcm', token: FCM_TOKEN, at: 2 });
    expect(fcmOnly.route('u')).toBe('native');
    expect(await fcmOnly.notify('u', t)).toEqual({ ok: true });
    expect(fcmSent).toEqual([FCM_TOKEN]);
    // APNs device was untouched.
    expect(store1.devices('u')).toHaveLength(2);

    // Only APNs configured: user with only FCM device gets route === null and clear error.
    const apnsSent: string[] = [];
    const apnsTransport: ApnsTransport = async (_origin, path) => {
      apnsSent.push(path);
      return { status: 200 };
    };
    const store2 = new PushStore(null);
    store2.addDevice('u', { platform: 'fcm', token: FCM_TOKEN, at: 1 });
    const apnsOnly = new Pusher(store2, { apns: new Apns(apnsConfig(), apnsTransport) });
    expect(apnsOnly.route('u')).toBeNull();
    expect(await apnsOnly.sendNative('u', t)).toEqual({ ok: false, error: 'This relay has no FCM service account.' });

    // Both configured: both fire; dead FCM token is pruned while live APNs and FCM tokens remain.
    const store3 = new PushStore(null);
    store3.addDevice('u', APNS_TOKEN, 'production', 1);
    store3.addDevice('u', { platform: 'fcm', token: FCM_TOKEN, at: 2 });
    store3.addDevice('u', { platform: 'fcm', token: FCM_TOKEN_2, at: 3 });
    fcmSent.length = 0;
    apnsSent.length = 0;
    const logs: string[] = [];
    const both = new Pusher(store3, {
      apns: new Apns(apnsConfig(), apnsTransport),
      fcm: new Fcm(fcmConfig(), { fetch: fcmFetch }),
      log: (m) => logs.push(m),
    });
    expect(both.route('u')).toBe('native');
    expect(await both.notify('u', t)).toEqual({ ok: true });
    expect(apnsSent).toEqual([`/3/device/${APNS_TOKEN}`]);
    expect(fcmSent).toEqual([FCM_TOKEN, FCM_TOKEN_2]);
    expect(store3.devices('u')).toEqual([
      { token: APNS_TOKEN, env: 'production', at: 1 },
      { platform: 'fcm', token: FCM_TOKEN, at: 2 },
    ]);
    expect(logs.join('\n')).toContain('fcm push failed');
    expect(logs.join('\n')).not.toContain(FCM_TOKEN_2);
  });
});
