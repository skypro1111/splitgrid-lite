import { mkdtempSync, readFileSync, statSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { describe, expect, it } from 'vitest';
import { alertText, BODY_MAX } from '../lib/alerts';
import { parseProducerMsg, type Alert } from '../lib/protocol';
import { MAX_MUTES, PushStore } from '../lib/push';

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
      sessionId: 's1',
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
