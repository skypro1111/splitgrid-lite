import { createDecipheriv } from 'node:crypto';
import { mkdtempSync, readFileSync, statSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { describe, expect, it } from 'vitest';
import { alertText, sessionAlert, sessionLink } from '../lib/alerts';
import type { Session } from '../lib/protocol';
import { barkInfo, barkRequest, parseBarkConfig, parseBarkKey, PushStore, Pusher } from '../lib/push';

const sess = (over: Partial<Session> = {}): Session => ({
  id: 's1',
  paneId: 'p',
  workspaceId: 'w',
  agent: 'claude',
  state: 'working',
  startedAt: 1,
  updatedAt: 2,
  pending: null,
  ...over,
});
const perm = (key: string) => ({ kind: 'permission' as const, key, tool: 'Bash', summary: 'rm -rf build' });
const question = { kind: 'question' as const, key: 'q', questions: [{ question: 'Which?', header: 'H', options: [], multiSelect: false }] };
const KEY = 'AbCdEfGhIjKlMnOpQrStUv';

describe('sessionAlert (the same cases as SplitGridKit)', () => {
  const working = sess();
  const p = sess({ state: 'waiting', pending: perm('k') });
  const q = sess({ state: 'waiting', pending: question as Session['pending'] });
  it('maps the transitions', () => {
    expect(sessionAlert(working, p)).toEqual({ kind: 'permission', tool: 'Bash', summary: 'rm -rf build' });
    expect(sessionAlert(working, q)).toEqual({ kind: 'question', question: 'Which?' });
    expect(sessionAlert(p, p)).toBeNull();
    expect(sessionAlert(p, q)).toEqual({ kind: 'question', question: 'Which?' });
    expect(sessionAlert(working, sess({ state: 'waiting' }))).toEqual({ kind: 'waiting' });
    expect(sessionAlert(working, sess({ state: 'done' }))).toEqual({ kind: 'finished' });
    expect(sessionAlert(sess({ state: 'ready' }), sess({ state: 'done' }))).toBeNull();
    expect(sessionAlert(undefined, p)).toBeNull();
    expect(sessionAlert(working, { ...p, parentId: 'x' })).toBeNull();
  });
});

describe('alertText', () => {
  it('says what the app says, links the session and keeps one thread per session', () => {
    const t = alertText({ kind: 'permission', tool: 'Bash', summary: 'rm -rf build' }, sess({ title: 'Fix CI' }), 'dev:env 1', 'Main');
    expect(t).toMatchObject({ title: 'Permission needed', subtitle: 'Main', body: 'Fix CI: rm -rf build', urgent: true });
    expect(t.url).toBe('splitgrid://session?producer=dev%3Aenv%201&session=s1');
    expect(t.thread).toMatch(/^[0-9a-f]{32}$/);
    const done = alertText({ kind: 'finished' }, sess({ agent: 'codex' }), 'dev:env 1', '');
    expect(done).toMatchObject({ title: 'Finished', body: 'Codex session', urgent: false, thread: t.thread });
    const long = alertText({ kind: 'question', question: 'x'.repeat(1000) }, sess(), 'p', 'W');
    expect(long.body.length).toBeLessThanOrEqual(400);
    expect(sessionLink('a&b', 'c')).toBe('splitgrid://session?producer=a%26b&session=c');
  });
});

describe('Bark settings', () => {
  it('takes the key or the URL Bark shows, and only Bark\'s server', () => {
    expect(parseBarkKey(` ${KEY} `)).toBe(KEY);
    expect(parseBarkKey(`https://api.day.app/${KEY}/`)).toBe(KEY);
    expect(parseBarkKey(`https://api.day.app/${KEY}/Title/Body?group=x`)).toBe(KEY);
    expect(parseBarkKey(`https://evil.example/${KEY}/`)).toBeNull();
    expect(parseBarkKey(`http://api.day.app/${KEY}/`)).toBeNull();
    expect(parseBarkKey('short')).toBeNull();
    expect(parseBarkKey('a/b')).toBeNull();
  });

  it('checks the encryption key and never tells the keys back', () => {
    expect(parseBarkConfig({ key: KEY })).toEqual({ ok: true, config: { key: KEY } });
    expect(parseBarkConfig({ key: KEY, encryptionKey: '' })).toEqual({ ok: true, config: { key: KEY } });
    expect(parseBarkConfig({ key: KEY, encryptionKey: 'tooshort' }).ok).toBe(false);
    expect(parseBarkConfig({ key: 7 }).ok).toBe(false);
    expect(parseBarkConfig(null).ok).toBe(false);
    const info = barkInfo({ key: KEY, encryptionKey: 'k'.repeat(32) });
    expect(info).toEqual({ keyHint: '…StUv', encrypted: true });
    expect(JSON.stringify(info)).not.toContain(KEY);
  });

  it('keeps settings per user in a private file across restarts', () => {
    const file = join(mkdtempSync(join(tmpdir(), 'push-')), 'data', 'push.json');
    const a = new PushStore(file);
    a.set('user_a', { key: KEY });
    a.set('user_b', { key: KEY, encryptionKey: 'k'.repeat(32) });
    a.set('user_b', null);
    expect(statSync(file).mode & 0o777).toBe(0o600);
    const b = new PushStore(file);
    expect(b.get('user_a')).toEqual({ key: KEY });
    expect(b.get('user_b')).toBeUndefined();
    expect(Object.keys(JSON.parse(readFileSync(file, 'utf8')).users)).toEqual(['user_a']);
  });
});

describe('barkRequest', () => {
  const t = alertText({ kind: 'question', question: 'Which?' }, sess(), 'dev:env', 'Main');
  it('sends the content in the clear without an encryption key', () => {
    const r = barkRequest({ key: KEY }, t, 'https://relay/notify-icon.png');
    expect(r).toMatchObject({ device_key: KEY, title: 'Question from Claude Code', subtitle: 'Main', group: 'Main', level: 'timeSensitive', icon: 'https://relay/notify-icon.png' });
    expect(r.url).toBe(t.url);
    expect(r.id).toBe(t.thread);
  });

  it('encrypts everything but the key, the link and the thread with AES-256-CBC', () => {
    const enc = 'k'.repeat(32);
    const iv = 'ABCDEFGHIJKLMNOP';
    const r = barkRequest({ key: KEY, encryptionKey: enc }, t, null, iv);
    expect(Object.keys(r).sort()).toEqual(['ciphertext', 'device_key', 'id', 'iv', 'url']);
    expect(JSON.stringify(r)).not.toContain('Which?');
    const d = createDecipheriv('aes-256-cbc', Buffer.from(enc), Buffer.from(iv));
    const plain = JSON.parse(Buffer.concat([d.update(Buffer.from(r.ciphertext, 'base64')), d.final()]).toString('utf8'));
    expect(plain).toMatchObject({ title: 'Question from Claude Code', body: 'Claude Code session: Which?', url: t.url, id: t.thread });
  });
});

describe('Pusher', () => {
  const t = alertText({ kind: 'finished' }, sess(), 'p', 'Main');
  function pusher(answer: () => Response | Promise<Response>, rateLimit = { count: 2, windowMs: 1000 }) {
    let now = 0;
    const calls: { url: string; body: Record<string, string> }[] = [];
    const store = new PushStore(null);
    const fetch = (async (url: string, init: RequestInit) => {
      calls.push({ url, body: JSON.parse(String(init.body)) });
      return answer();
    }) as unknown as typeof globalThis.fetch;
    const p = new Pusher(store, { fetch, now: () => now, rateLimit });
    return { p, store, calls, advance: (ms: number) => (now += ms) };
  }
  const ok = () => new Response(JSON.stringify({ code: 200, message: 'success' }));

  it('sends nothing for a user without Bark, and posts to Bark\'s /push otherwise', async () => {
    const { p, store, calls } = pusher(ok);
    expect(await p.notify('user_a', t)).toEqual({ ok: false, error: 'not set up' });
    store.set('user_a', { key: KEY });
    expect(await p.notify('user_a', t)).toEqual({ ok: true });
    expect(calls).toHaveLength(1);
    expect(calls[0].url).toBe('https://api.day.app/push');
    expect(calls[0].body.device_key).toBe(KEY);
  });

  it('holds a user to the rate, and says why Bark refused', async () => {
    const { p, store, calls, advance } = pusher(ok);
    store.set('user_a', { key: KEY });
    await p.notify('user_a', t);
    await p.notify('user_a', t);
    expect(await p.notify('user_a', t)).toEqual({ ok: false, error: 'rate limited' });
    advance(1000);
    expect((await p.notify('user_a', t)).ok).toBe(true);
    expect(calls).toHaveLength(3);
    const bad = pusher(() => new Response(JSON.stringify({ code: 400, message: 'failed to get device token' }), { status: 400 }));
    expect(await bad.p.send({ key: KEY }, t)).toEqual({ ok: false, error: 'Bark refused the push: failed to get device token' });
    const down = pusher(() => Promise.reject(new Error('ECONNREFUSED')));
    expect(await down.p.send({ key: KEY }, t)).toEqual({ ok: false, error: "Couldn't reach Bark: ECONNREFUSED" });
  });
});
