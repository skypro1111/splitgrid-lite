import { createDecipheriv } from 'node:crypto';
import { mkdtempSync, readFileSync, statSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { describe, expect, it } from 'vitest';
import { alertText, BODY_MAX, sessionAlert, sessionLink } from '../lib/alerts';
import type { Session } from '../lib/protocol';
import { barkInfo, barkRequest, MAX_MUTES, parseBarkConfig, parseBarkKey, PushStore, Pusher } from '../lib/push';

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

const ctx = (over: Partial<Session> = {}, lastText = '') => ({ windowName: 'Main', workspaceName: 'splitgrid-rs', session: sess(over), lastText });

describe('alertText', () => {
  it('names the agent, the window and the workspace, and says what is asked', () => {
    const t = alertText({ kind: 'permission', tool: 'Bash', summary: 'rm -rf build' }, ctx({ title: 'Fix CI' }), 'dev:env 1');
    expect(t).toMatchObject({ title: 'Claude Code · Permission needed', subtitle: 'Main › splitgrid-rs', body: 'Fix CI\nBash: rm -rf build', urgent: true, group: 'Main' });
    expect(t.url).toBe('splitgrid://session?producer=dev%3Aenv%201&session=s1');
    expect(t.thread).toMatch(/^[0-9a-f]{32}$/);
    expect(sessionLink('a&b', 'c')).toBe('splitgrid://session?producer=a%26b&session=c');
  });

  it('shows a question with its options', () => {
    const pending = { kind: 'question' as const, key: 'q', questions: [{ question: 'Which CSS?', options: [{ label: 'Modules' }, { label: 'Tailwind' }] }] };
    const t = alertText({ kind: 'question', question: 'Which CSS?' }, ctx({ agent: 'codex', state: 'waiting', pending }), 'p');
    expect(t.title).toBe('Codex · Question');
    expect(t.body).toBe('Which CSS?\n1. Modules\n2. Tailwind');
  });

  it('shows the agent\'s last message as plain text when it finishes, clipped', () => {
    const md = '## Done\n\nFixed **two** tests in `retry.rs`, see [the PR](https://x/1).\n\n```sh\ncargo test\n```';
    const t = alertText({ kind: 'finished' }, ctx({ title: 'Fix CI' }, md), 'p');
    expect(t).toMatchObject({ title: 'Claude Code · Finished', urgent: false });
    expect(t.body).toBe('Fix CI\nDone\n\nFixed two tests in retry.rs, see the PR.\n\ncargo test');
    const long = alertText({ kind: 'finished' }, ctx({}, 'x'.repeat(5000)), 'p');
    // A huge reply full of unclosed marks is cut before any of it is parsed.
    const t0 = performance.now();
    alertText({ kind: 'finished' }, ctx({}, `${'**['.repeat(200_000)}${' \n'.repeat(100_000)}`), 'p');
    expect(performance.now() - t0).toBeLessThan(200);
    expect(long.body.length).toBeLessThanOrEqual(BODY_MAX);
    const bare = alertText({ kind: 'waiting' }, { ...ctx({ agent: 'antigravity' }), windowName: '', workspaceName: '' }, 'p');
    expect(bare).toMatchObject({ body: 'Antigravity session', subtitle: '', group: 'SplitGrid' });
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
    expect(b.mutes('user_a')).toEqual({ workspaces: [{ producerId: 'dev:env', workspaceId: 'w1' }], sessions: [{ producerId: 'dev:env', sessionId: 's9' }] });
    b.setMuted('user_a', 'workspace', 'dev:env', 'w1', false);
    b.setMuted('user_a', 'session', 'dev:env', 's9', false);
    expect(new PushStore(file).mutes('user_a')).toEqual({ workspaces: [], sessions: [] });
    expect(JSON.parse(readFileSync(file, 'utf8')).mutes).toBeUndefined();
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

describe('barkRequest', () => {
  const t = alertText({ kind: 'question', question: 'Which?' }, ctx(), 'dev:env');
  it('sends the content in the clear without an encryption key', () => {
    const r = barkRequest({ key: KEY }, t, 'https://relay/notify-icon.png');
    expect(r).toMatchObject({ device_key: KEY, title: 'Claude Code · Question', subtitle: 'Main › splitgrid-rs', group: 'Main', level: 'timeSensitive', icon: 'https://relay/notify-icon.png' });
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
    expect(plain).toMatchObject({ title: 'Claude Code · Question', body: 'Which?', url: t.url, id: t.thread });
  });
});

describe('Pusher', () => {
  const t = alertText({ kind: 'finished' }, ctx(), 'p');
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
