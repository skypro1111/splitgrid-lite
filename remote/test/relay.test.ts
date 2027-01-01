import { describe, expect, it } from 'vitest';
import type { Item, Session, ToViewer } from '../lib/protocol';
import { applyMuteRequest, applyProducerMuteSet, PushStore } from '../lib/push';
import { CLOSE, Relay, type AlertEvent, type Conn, type FileSink, type PushRegisterEvent, type PushUnregisterEvent } from '../lib/relay';

class FakeConn implements Conn {
  sent: unknown[] = [];
  closed: { code: number; reason: string } | null = null;
  send(data: string) {
    this.sent.push(JSON.parse(data));
  }
  close(code: number, reason: string) {
    this.closed = { code, reason };
  }
  take<T = ToViewer>(): T[] {
    const out = this.sent as T[];
    this.sent = [];
    return out;
  }
  last<T = ToViewer>(): T {
    return this.sent.at(-1) as T;
  }
}

function setup(opts: ConstructorParameters<typeof Relay>[0] = {}) {
  let t = 1_000_000;
  let n = 0;
  const relay = new Relay({ now: () => t, newId: () => `r${++n}`, ...opts });
  return {
    relay,
    advance: (ms: number) => {
      t += ms;
    },
    now: () => t,
  };
}

const hello = (deviceId = 'dev1', envId = 'env1', control = true) => ({
  t: 'hello',
  v: 2,
  producerId: `${deviceId}:${envId}`,
  deviceId,
  deviceName: 'Test Mac',
  envId,
  envName: 'Main',
  control,
});

const session = (id: string, over: Partial<Session> = {}): Session => ({
  id,
  paneId: 'pane1',
  workspaceId: 'ws1',
  agent: 'claude',
  state: 'working',
  startedAt: 1,
  updatedAt: 2,
  pending: null,
  ...over,
});

const item = (seq: number, over: Partial<Item> = {}): Item => ({ id: `i${seq}`, seq, kind: 'assistant', text: `msg ${seq}`, ...over });

/** A window's socket: the relay's `viewers` and `sync` frames are kept apart from what it is asked (`cmd`, `open`). */
class ProducerConn extends FakeConn {
  private status: unknown[] = [];
  send(data: string) {
    const m = JSON.parse(data) as { t?: string };
    if (m.t === 'viewers' || m.t === 'sync') this.status.push(m);
    else this.sent.push(m);
  }
  relayFrames() {
    const out = this.status;
    this.status = [];
    return out;
  }
}

function connectProducer(relay: Relay, user = 'user_a', deviceId = 'dev1', envId = 'env1', control = true) {
  const conn = new ProducerConn();
  const link = relay.connectProducer(user, conn);
  const send = (m: unknown) => link.onMessage(JSON.stringify(m));
  send(hello(deviceId, envId, control));
  return { conn, link, send, pid: `${deviceId}:${envId}`, relayFrames: () => conn.relayFrames() };
}

function connectViewer(relay: Relay, user = 'user_a') {
  const conn = new FakeConn();
  const link = relay.connectViewer(user, conn);
  const send = (m: unknown) => link.onMessage(JSON.stringify(m));
  return { conn, link, send };
}

describe('snapshot and sync', () => {
  it('sends an empty snapshot first, then forwards producer messages', () => {
    const { relay } = setup();
    const v = connectViewer(relay);
    expect(v.conn.take()).toEqual([{ t: 'snapshot', producers: [] }]);
    const p = connectProducer(relay);
    p.send({ t: 'tree', workspaces: [{ id: 'ws1', name: 'W', panes: [{ id: 'pane1', title: 'T', sessionIds: ['s1'] }] }] });
    p.send({ t: 'session', session: session('s1') });
    p.send({ t: 'synced' });
    const msgs = v.conn.take();
    expect(msgs.map((m) => (m.t === 'fwd' ? m.msg.t : m.t))).toEqual(['hello', 'tree', 'session', 'synced']);
    expect(msgs.every((m) => m.t === 'fwd' && m.producerId === 'dev1:env1')).toBe(true);
  });

  it('keeps nothing a window streams: a late viewer gets the online windows only, and each is asked to sync', () => {
    const { relay } = setup();
    const p = connectProducer(relay);
    const off = connectProducer(relay, 'user_a', 'dev2', 'env2');
    p.send({ t: 'tree', workspaces: [{ id: 'ws1', name: 'W', panes: [] }] });
    p.send({ t: 'session', session: session('s1') });
    p.send({ t: 'items', sessionId: 's1', reset: true, items: [item(1)] });
    p.send({ t: 'commands', sessionId: 's1', commands: [{ name: 'compact', source: 'builtin' }] });
    off.link.onClose();
    expect(p.relayFrames()).toEqual([{ t: 'viewers', count: 0 }]);
    const v = connectViewer(relay);
    const [snap] = v.conn.take();
    if (snap.t !== 'snapshot') throw new Error('snapshot first');
    expect(snap.producers).toEqual([
      { producerId: 'dev1:env1', deviceId: 'dev1', deviceName: 'Test Mac', envId: 'env1', envName: 'Main', online: true, control: true, v: 2, workspaces: [], sessions: [] },
    ]);
    expect(JSON.stringify(snap)).not.toContain('msg 1');
    expect(p.relayFrames()).toEqual([{ t: 'viewers', count: 1 }, { t: 'sync' }]);
  });

  it('tells windows the viewer count; a window that says hello while viewers are there is asked to sync', () => {
    const { relay } = setup();
    const v1 = connectViewer(relay);
    const p = connectProducer(relay);
    expect(p.relayFrames()).toEqual([{ t: 'viewers', count: 1 }, { t: 'sync' }]);
    const v2 = connectViewer(relay);
    expect(p.relayFrames()).toEqual([{ t: 'viewers', count: 2 }, { t: 'sync' }]);
    v1.link.onClose();
    v2.link.onClose();
    expect(p.relayFrames()).toEqual([{ t: 'viewers', count: 1 }, { t: 'viewers', count: 0 }]);
    // A repeated hello on the same socket only refreshes names and control: no new sync.
    p.send({ ...hello(), envName: 'Renamed' });
    expect(p.relayFrames()).toEqual([]);
    // Another user's viewer is not counted.
    connectViewer(relay, 'user_b');
    expect(p.relayFrames()).toEqual([]);
  });

  it('forwards sessions with tasks, model and subagent fields as they are; a malformed task list is dropped', () => {
    const { relay } = setup();
    const p = connectProducer(relay);
    const v = connectViewer(relay);
    v.conn.take();
    const tasks = [{ id: 'b1', kind: 'workflow', title: 'Deploy', state: 'paused', startedAt: 10, background: true, sessionId: 's1/a1' }];
    p.send({ t: 'session', session: session('s1', { tasks, model: 'Opus 5.5' }) });
    p.send({ t: 'session', session: session('s1/a1', { parentId: 's1', taskId: 'b1' }) });
    p.send({ t: 'session', session: { ...session('s2'), tasks: 'nope' } });
    const msgs = v.conn.take();
    const sessions = msgs.map((m) => (m.t === 'fwd' && m.msg.t === 'session' ? m.msg.session : null));
    expect(sessions[0]).toMatchObject({ tasks, model: 'Opus 5.5' });
    expect(sessions[1]).toMatchObject({ parentId: 's1', taskId: 'b1' });
    expect(sessions[2]?.tasks).toBeUndefined();
    expect(p.conn.closed).toBeNull();
  });

  it('forwards items and gone of any session (Lite decides what it streams)', () => {
    const { relay } = setup();
    const p = connectProducer(relay);
    const v = connectViewer(relay);
    v.conn.take();
    p.send({ t: 'items', sessionId: 'ghost', items: [item(1)] });
    p.send({ t: 'gone', sessionId: 'ghost' });
    expect(v.conn.take().map((m) => (m.t === 'fwd' ? m.msg.t : m.t))).toEqual(['items', 'gone']);
  });
});

describe('open and backlog', () => {
  function opened(opts: ConstructorParameters<typeof Relay>[0] = {}) {
    const env = setup(opts);
    const p = connectProducer(env.relay);
    const v = connectViewer(env.relay);
    v.conn.take();
    p.conn.take();
    p.relayFrames();
    return { ...env, p, v };
  }

  it('asks the window and sends its answer to the viewer that opened the session only', () => {
    const { relay, p, v } = opened();
    const other = connectViewer(relay);
    other.conn.take();
    v.send({ t: 'open', producerId: 'dev1:env1', sessionId: 's1' });
    expect(p.conn.take()).toEqual([{ t: 'open', id: 'r1', sessionId: 's1' }]);
    p.send({ t: 'backlog', id: 'r1', sessionId: 's1', items: [item(1), item(2)] });
    expect(v.conn.take()).toEqual([{ t: 'backlog', producerId: 'dev1:env1', sessionId: 's1', items: [item(1), item(2)] }]);
    expect(other.conn.take()).toEqual([]);
    // Answered: a late or repeated frame is dropped.
    p.send({ t: 'backlog', id: 'r1', sessionId: 's1', items: [item(3)] });
    expect(v.conn.take()).toEqual([]);
  });

  it('an empty answer still replaces; an unknown or offline window gets no open', () => {
    const { p, v } = opened();
    v.send({ t: 'open', producerId: 'dev1:env1', sessionId: 'nope' });
    p.send({ t: 'backlog', id: 'r1', sessionId: 'nope', items: [] });
    expect(v.conn.take()).toEqual([{ t: 'backlog', producerId: 'dev1:env1', sessionId: 'nope', items: [] }]);
    p.conn.take();
    v.send({ t: 'open', producerId: 'x:y', sessionId: 's1' });
    p.link.onClose();
    v.conn.take();
    v.send({ t: 'open', producerId: 'dev1:env1', sessionId: 's1' });
    expect(p.conn.take()).toEqual([]);
    expect(v.conn.take()).toEqual([]);
  });

  it('joins the window\'s frames (more) into one backlog: the first replaces, the rest append', () => {
    const { p, v } = opened();
    v.send({ t: 'open', producerId: 'dev1:env1', sessionId: 's1' });
    p.send({ t: 'backlog', id: 'r1', sessionId: 's1', items: [item(1)], more: true });
    p.send({ t: 'backlog', id: 'r1', sessionId: 's1', items: [item(2)], more: true });
    p.send({ t: 'backlog', id: 'r1', sessionId: 's1', items: [] });
    expect(v.conn.take()).toEqual([
      { t: 'backlog', producerId: 'dev1:env1', sessionId: 's1', items: [item(1)] },
      { t: 'backlog', producerId: 'dev1:env1', sessionId: 's1', items: [item(2)], append: true },
    ]);
  });

  it('re-splits a frame to the viewer budget', () => {
    const { p, v } = opened({ backlogFrameBytes: 2000 });
    v.send({ t: 'open', producerId: 'dev1:env1', sessionId: 's1' });
    const items = Array.from({ length: 20 }, (_, i) => item(i, { text: 'x'.repeat(300) }));
    p.send({ t: 'backlog', id: 'r1', sessionId: 's1', items });
    const frames = v.conn.take().filter((m) => m.t === 'backlog');
    expect(frames.length).toBeGreaterThan(1);
    expect(frames.every((f, i) => (i === 0 ? f.append === undefined : f.append === true))).toBe(true);
    expect(frames.flatMap((f) => f.items).map((i) => i.seq)).toEqual(items.map((i) => i.seq));
  });

  it('takes an answer only from that window, for that session; a repeated open replaces the older', () => {
    const { relay, p, v } = opened();
    const p2 = connectProducer(relay, 'user_a', 'dev2', 'env2');
    v.conn.take();
    v.send({ t: 'open', producerId: 'dev1:env1', sessionId: 's1' });
    p2.send({ t: 'backlog', id: 'r1', sessionId: 's1', items: [item(9)] });
    p.send({ t: 'backlog', id: 'r1', sessionId: 's2', items: [item(9)] });
    expect(v.conn.take()).toEqual([]);
    v.send({ t: 'open', producerId: 'dev1:env1', sessionId: 's1' });
    p.send({ t: 'backlog', id: 'r1', sessionId: 's1', items: [item(1)] });
    expect(v.conn.take()).toEqual([]);
    p.send({ t: 'backlog', id: 'r2', sessionId: 's1', items: [item(2)] });
    expect(v.conn.take()).toEqual([{ t: 'backlog', producerId: 'dev1:env1', sessionId: 's1', items: [item(2)] }]);
  });

  it('forgets an open after 30 s without an answer, when the viewer leaves, or the window goes', () => {
    const { relay, p, v, advance } = opened();
    v.send({ t: 'open', producerId: 'dev1:env1', sessionId: 's1' });
    advance(30_000);
    relay.sweep();
    p.send({ t: 'backlog', id: 'r1', sessionId: 's1', items: [item(1)] });
    expect(v.conn.take()).toEqual([]);
    v.send({ t: 'open', producerId: 'dev1:env1', sessionId: 's1' });
    v.link.onClose();
    p.send({ t: 'backlog', id: 'r2', sessionId: 's1', items: [item(1)] });
    expect(v.conn.take()).toEqual([]);
  });
});

describe('producer lifecycle', () => {
  it('rejects anything before hello and a mismatched producerId', () => {
    const { relay } = setup();
    const conn = new FakeConn();
    const link = relay.connectProducer('user_a', conn);
    link.onMessage(JSON.stringify({ t: 'tree', workspaces: [] }));
    expect(conn.closed?.code).toBe(CLOSE.protocol);

    const conn2 = new FakeConn();
    const link2 = relay.connectProducer('user_a', conn2);
    link2.onMessage(JSON.stringify({ ...hello(), producerId: 'other' }));
    expect(conn2.closed?.code).toBe(CLOSE.protocol);

    const conn3 = new FakeConn();
    relay.connectProducer('user_a', conn3).onMessage('not json');
    expect(conn3.closed?.code).toBe(CLOSE.protocol);
  });

  it('ignores unknown message types and invalid known ones after hello', () => {
    const { relay } = setup();
    const p = connectProducer(relay);
    const v = connectViewer(relay);
    v.conn.take();
    p.send({ t: 'future-thing', x: 1 });
    p.send({ t: 'session', session: { id: 's1' } });
    expect(p.conn.closed).toBeNull();
    expect(v.conn.take()).toEqual([]);
  });

  it('forgets a window when it goes offline: viewers keep its state themselves', () => {
    const { relay } = setup();
    const p = connectProducer(relay);
    const v = connectViewer(relay);
    v.conn.take();
    p.link.onClose();
    expect(v.conn.take()).toEqual([{ t: 'offline', producerId: 'dev1:env1' }]);
    expect(connectViewer(relay).conn.last()).toEqual({ t: 'snapshot', producers: [] });
    expect(relay.stats()).toMatchObject({ online: 0 });
  });

  it('a second socket for the same window replaces the first; the old close does not mark it offline', () => {
    const { relay } = setup();
    const p1 = connectProducer(relay);
    const v = connectViewer(relay);
    v.conn.take();
    const p2 = connectProducer(relay);
    expect(p1.conn.closed?.code).toBe(CLOSE.replaced);
    const msgs = v.conn.take();
    expect(msgs.map((m) => (m.t === 'fwd' ? `fwd:${m.msg.t}` : m.t))).toEqual(['offline', 'fwd:hello']);
    expect(p2.relayFrames()).toEqual([{ t: 'viewers', count: 1 }, { t: 'sync' }]);
    p1.link.onClose(); // the transport's close event arrives later
    expect(v.conn.take()).toEqual([]);
    const snap = connectViewer(relay).conn.last();
    if (snap.t !== 'snapshot') throw new Error();
    expect(snap.producers[0].online).toBe(true);
    // The replaced socket's messages are ignored.
    p1.send({ t: 'gone', sessionId: 's1' });
    expect(v.conn.take().filter((m) => m.t === 'fwd' && m.msg.t === 'gone')).toEqual([]);
  });
});

describe('commands', () => {
  function ready(control = true) {
    const env = setup();
    const p = connectProducer(env.relay, 'user_a', 'dev1', 'env1', control);
    p.send({ t: 'session', session: session('s1') });
    const v = connectViewer(env.relay);
    v.conn.take();
    p.conn.take();
    return { ...env, p, v };
  }
  const prompt = (id: string, over: Record<string, unknown> = {}) => ({
    t: 'cmd',
    id,
    producerId: 'dev1:env1',
    sessionId: 's1',
    action: 'prompt',
    text: 'hello',
    ...over,
  });

  it('forwards a prompt with a relay id and routes the result back with the viewer id', () => {
    const { p, v } = ready();
    v.send(prompt('c1'));
    expect(p.conn.take()).toEqual([{ t: 'cmd', id: 'r1', sessionId: 's1', action: 'prompt', text: 'hello' }]);
    v.send({ t: 'cmd', id: 'c2', producerId: 'dev1:env1', sessionId: 's1', action: 'interrupt' });
    expect(p.conn.take()).toEqual([{ t: 'cmd', id: 'r2', sessionId: 's1', action: 'interrupt' }]);
    p.send({ t: 'cmdResult', id: 'r2', ok: false, error: 'pane gone' });
    p.send({ t: 'cmdResult', id: 'r1', ok: true });
    expect(v.conn.take()).toEqual([
      { t: 'cmdResult', id: 'c2', ok: false, error: 'pane gone' },
      { t: 'cmdResult', id: 'c1', ok: true },
    ]);
    // A second answer for the same id is dropped.
    p.send({ t: 'cmdResult', id: 'r1', ok: true });
    expect(v.conn.take()).toEqual([]);
  });

  it('refuses when control is off, and follows control changes', () => {
    const { p, v } = ready(false);
    v.send(prompt('c1'));
    expect(p.conn.take()).toEqual([]);
    expect(v.conn.take()).toEqual([{ t: 'cmdResult', id: 'c1', ok: false, error: expect.stringContaining('control') }]);
    p.send({ t: 'control', control: true });
    v.conn.take();
    v.send(prompt('c2'));
    expect(p.conn.take()).toHaveLength(1);
    p.send({ t: 'control', control: false });
    v.conn.take();
    v.send(prompt('c3'));
    expect(p.conn.take()).toEqual([]);
    expect(v.conn.last()).toMatchObject({ t: 'cmdResult', id: 'c3', ok: false });
  });

  it('refuses for an offline or unknown producer and an empty prompt; an unknown session is the window\'s call', () => {
    const { p, v } = ready();
    v.send(prompt('a', { producerId: 'x:y' }));
    v.send(prompt('c', { text: '   ' }));
    v.send(prompt('b', { sessionId: 'nope' }));
    const [fwd] = p.conn.take<{ id: string; sessionId: string }>();
    expect(fwd).toMatchObject({ t: 'cmd', sessionId: 'nope', action: 'prompt', text: 'hello' });
    p.send({ t: 'cmdResult', id: fwd.id, ok: false, error: 'unknown_session' });
    p.link.onClose();
    v.send(prompt('d'));
    const res = v.conn.take().filter((m) => m.t === 'cmdResult');
    expect(res.map((m) => m.t === 'cmdResult' && [m.id, m.ok, m.error])).toEqual([
      ['a', false, 'the window is offline'],
      ['c', false, 'empty prompt'],
      ['b', false, 'unknown_session'],
      ['d', false, 'the window is offline'],
    ]);
    expect(p.conn.take()).toEqual([]);
  });

  it('fails pending commands when the producer goes offline or does not answer in time', () => {
    const { relay, p, v, advance } = ready();
    v.send(prompt('c1'));
    advance(29_999);
    relay.sweep();
    expect(v.conn.take()).toEqual([]);
    advance(1);
    relay.sweep();
    expect(v.conn.take()).toEqual([{ t: 'cmdResult', id: 'c1', ok: false, error: expect.any(String) }]);
    v.send(prompt('c2'));
    p.link.onClose();
    expect(v.conn.take()).toEqual([
      { t: 'cmdResult', id: 'c2', ok: false, error: expect.any(String) },
      { t: 'offline', producerId: 'dev1:env1' },
    ]);
  });

  it('rate limits to 10 commands per 10 s per viewer', () => {
    const { p, v, advance } = ready();
    for (let i = 0; i < 10; i++) v.send(prompt(`c${i}`));
    expect(p.conn.take()).toHaveLength(10);
    v.send(prompt('c10'));
    expect(p.conn.take()).toHaveLength(0);
    expect(v.conn.last()).toEqual({ t: 'cmdResult', id: 'c10', ok: false, error: expect.stringContaining('rate') });
    advance(10_000);
    v.send(prompt('c11'));
    expect(p.conn.take()).toHaveLength(1);
  });

  it('the rate limit is per viewer', () => {
    const { relay, p, v } = ready();
    const v2 = connectViewer(relay);
    for (let i = 0; i < 11; i++) v.send(prompt(`a${i}`));
    v2.send(prompt('b0'));
    expect(p.conn.take()).toHaveLength(11);
  });

  it('routes results to the viewer that sent the command, even with equal ids', () => {
    const { relay, p, v } = ready();
    const v2 = connectViewer(relay);
    v2.conn.take();
    v.send(prompt('same'));
    v2.send(prompt('same', { text: 'other' }));
    const cmds = p.conn.take<{ id: string; text: string }>();
    expect(cmds.map((c) => c.text)).toEqual(['hello', 'other']);
    p.send({ t: 'cmdResult', id: cmds[1].id, ok: true });
    expect(v.conn.take()).toEqual([]);
    expect(v2.conn.take()).toEqual([{ t: 'cmdResult', id: 'same', ok: true }]);
    p.send({ t: 'cmdResult', id: cmds[0].id, ok: false, error: 'no' });
    expect(v.conn.take()).toEqual([{ t: 'cmdResult', id: 'same', ok: false, error: 'no' }]);
    expect(v2.conn.take()).toEqual([]);
  });

  const base = { t: 'cmd', producerId: 'dev1:env1', sessionId: 's1' } as const;
  const permission = (id: string, over: Record<string, unknown> = {}) => ({ ...base, id, action: 'permission', key: 'k1', option: 2, ...over });
  const answer = (id: string, over: Record<string, unknown> = {}) => ({
    ...base,
    id,
    action: 'answer',
    key: 'k1',
    answers: [{ picks: [2] }, { picks: [1, 3] }, { picks: [], other: 'something else' }],
    ...over,
  });

  it('forwards permission and answer with a relay id, only the fields of their action', () => {
    const { p, v } = ready();
    v.send(permission('c1', { text: 'ignored', answers: [{ picks: [1] }] }));
    expect(p.conn.take()).toEqual([{ t: 'cmd', id: 'r1', sessionId: 's1', action: 'permission', key: 'k1', option: 2 }]);
    v.send(answer('c2', { option: 4 }));
    expect(p.conn.take()).toEqual([
      { t: 'cmd', id: 'r2', sessionId: 's1', action: 'answer', key: 'k1', answers: [{ picks: [2] }, { picks: [1, 3] }, { picks: [], other: 'something else' }] },
    ]);
    p.send({ t: 'cmdResult', id: 'r1', ok: false, error: 'stale_pending' });
    p.send({ t: 'cmdResult', id: 'r2', ok: true });
    expect(v.conn.take()).toEqual([
      { t: 'cmdResult', id: 'c1', ok: false, error: 'stale_pending' },
      { t: 'cmdResult', id: 'c2', ok: true },
    ]);
  });

  it('refuses malformed permission and answer commands without forwarding them', () => {
    const { p, v } = ready();
    const bad = [
      permission('p-nokey', { key: undefined }),
      permission('p-emptykey', { key: '' }),
      permission('p-noopt', { option: undefined }),
      permission('p-zero', { option: 0 }),
      permission('p-ten', { option: 10 }),
      permission('p-frac', { option: 1.5 }),
      answer('a-nokey', { key: undefined }),
      answer('a-none', { answers: undefined }),
      answer('a-empty', { answers: [] }),
      answer('a-unanswered', { answers: [{ picks: [1] }, { picks: [] }] }),
      answer('a-blank', { answers: [{ picks: [], other: '   ' }] }),
      answer('a-pick0', { answers: [{ picks: [0] }] }),
      answer('a-pick10', { answers: [{ picks: [10] }] }),
      answer('a-manypicks', { answers: [{ picks: [1, 2, 3, 4, 5, 6, 7, 8, 9, 1] }] }),
      answer('a-manyq', { answers: Array.from({ length: 21 }, () => ({ picks: [1] })) }),
      answer('a-longother', { answers: [{ picks: [], other: 'x'.repeat(2049) }] }),
      answer('a-longbytes', { answers: [{ picks: [], other: 'é'.repeat(1025) }] }), // 2050 bytes in UTF-8
      answer('a-badshape', { answers: [{ other: 'no picks' }] }),
    ];
    for (const m of bad) v.send(m);
    expect(p.conn.take()).toEqual([]);
    const res = v.conn.take();
    expect(res.map((m) => m.t === 'cmdResult' && [m.id, m.ok])).toEqual(bad.map((m) => [m.id, false]));
  });

  it('accepts the limits: 20 questions, 9 picks, 2 KiB of other text', () => {
    const { p, v } = ready();
    v.send(answer('c1', { answers: Array.from({ length: 20 }, () => ({ picks: [1, 2, 3, 4, 5, 6, 7, 8, 9] })) }));
    v.send(answer('c2', { answers: [{ picks: [], other: 'é'.repeat(1024) }] }));
    expect(p.conn.take()).toHaveLength(2);
    expect(v.conn.take()).toEqual([]);
  });

  it('gates permission and answer like prompts: control, online, rate limit', () => {
    const { p, v } = ready(false);
    v.send(permission('c1'));
    v.send(answer('c2'));
    expect(p.conn.take()).toEqual([]);
    expect(v.conn.take()).toEqual([
      { t: 'cmdResult', id: 'c1', ok: false, error: expect.stringContaining('control') },
      { t: 'cmdResult', id: 'c2', ok: false, error: expect.stringContaining('control') },
    ]);
    p.send({ t: 'control', control: true });
    v.conn.take();
    // 2 refused above count towards the limit too, as for prompts.
    for (let i = 0; i < 8; i++) v.send(i % 2 ? permission(`k${i}`) : answer(`k${i}`));
    expect(p.conn.take()).toHaveLength(8);
    v.send(permission('c10'));
    expect(v.conn.last()).toEqual({ t: 'cmdResult', id: 'c10', ok: false, error: expect.stringContaining('rate') });
    expect(p.conn.take()).toEqual([]);
  });

  it('refuses permission and answer for an offline producer', () => {
    const { p, v } = ready();
    p.link.onClose();
    v.conn.take();
    v.send(permission('c1'));
    v.send(answer('c2'));
    expect(v.conn.take()).toEqual([
      { t: 'cmdResult', id: 'c1', ok: false, error: expect.stringContaining('offline') },
      { t: 'cmdResult', id: 'c2', ok: false, error: expect.stringContaining('offline') },
    ]);
  });

  it('sends a command only to the producer named, and accepts its result only from that producer', () => {
    const { relay, p, v } = ready();
    const q = connectProducer(relay, 'user_a', 'dev2', 'env9');
    q.send({ t: 'session', session: session('s1') }); // same session id in another window
    q.conn.take();
    v.conn.take();
    v.send(prompt('c1', { producerId: 'dev2:env9' }));
    expect(p.conn.take()).toEqual([]);
    const [cmd] = q.conn.take<{ id: string }>();
    expect(cmd).toMatchObject({ t: 'cmd', sessionId: 's1' });
    p.send({ t: 'cmdResult', id: cmd.id, ok: true }); // wrong producer: ignored
    expect(v.conn.take()).toEqual([]);
    q.send({ t: 'cmdResult', id: cmd.id, ok: true });
    expect(v.conn.take()).toEqual([{ t: 'cmdResult', id: 'c1', ok: true }]);
  });
});

describe('sweep and invalid input', () => {
  it('a sweep between a producer socket opening and its hello keeps the room', () => {
    const { relay } = setup();
    const conn = new FakeConn();
    const link = relay.connectProducer('user_a', conn);
    relay.sweep();
    link.onMessage(JSON.stringify(hello()));
    const snap = connectViewer(relay).conn.last();
    if (snap.t !== 'snapshot') throw new Error();
    expect(snap.producers.map((p) => p.producerId)).toEqual(['dev1:env1']);
  });

  it('an invalid command is answered with ok:false', () => {
    const { relay } = setup();
    connectProducer(relay);
    const v = connectViewer(relay);
    v.conn.take();
    v.send({ t: 'cmd', id: 'big', producerId: 'dev1:env1', sessionId: 's1', action: 'prompt', text: 'x'.repeat(70 * 1024) });
    v.send({ t: 'cmd', id: 'bad', producerId: 'dev1:env1', sessionId: 's1', action: 'approve' });
    expect(v.conn.take()).toMatchObject([
      { t: 'cmdResult', id: 'big', ok: false },
      { t: 'cmdResult', id: 'bad', ok: false },
    ]);
  });
});

describe('room isolation', () => {
  it('keeps two users apart', () => {
    const { relay } = setup();
    const a = connectProducer(relay, 'user_a');
    const b = connectProducer(relay, 'user_b'); // same producer id, different user
    const va = connectViewer(relay, 'user_a');
    const vb = connectViewer(relay, 'user_b');
    va.conn.take();
    vb.conn.take();
    expect([a.relayFrames(), b.relayFrames()]).toEqual([
      [{ t: 'viewers', count: 0 }, { t: 'viewers', count: 1 }, { t: 'sync' }],
      [{ t: 'viewers', count: 0 }, { t: 'viewers', count: 1 }, { t: 'sync' }],
    ]);
    a.send({ t: 'session', session: session('sa') });
    a.send({ t: 'items', sessionId: 'sa', items: [item(1)] });
    expect(vb.conn.take()).toEqual([]);
    expect(va.conn.take()).toHaveLength(2);

    // Viewer B reaches only its own window (which refuses a session it doesn't have), never A's.
    a.conn.take();
    b.conn.take();
    vb.send({ t: 'cmd', id: 'x', producerId: 'dev1:env1', sessionId: 'sa', action: 'interrupt' });
    vb.send({ t: 'open', producerId: 'dev1:env1', sessionId: 'sa' });
    expect(a.conn.take()).toEqual([]);
    expect(b.conn.take().map((m) => (m as { t: string }).t)).toEqual(['cmd', 'open']);
    // A's answer to an id B's window was given goes nowhere.
    a.send({ t: 'backlog', id: 'r2', sessionId: 'sa', items: [item(1)] });
    expect(vb.conn.take()).toEqual([]);

    a.link.onClose();
    expect(vb.conn.take()).toEqual([]);
    expect(va.conn.take()).toEqual([{ t: 'offline', producerId: 'dev1:env1' }]);
  });
});

describe('pending', () => {
  it('keeps key and permission options, and drops a malformed options list but not the session', () => {
    const { relay } = setup();
    const p = connectProducer(relay);
    const v = connectViewer(relay);
    v.conn.take();
    const perm = { kind: 'permission', key: 'pk', tool: 'Bash', summary: 'Bash: ls', options: [{ n: 1, label: 'Yes' }, { n: 2, label: "Yes, and don't ask again" }] };
    const q = { kind: 'question', key: 'qk', questions: [{ question: 'Which?', multi: true, options: [{ label: 'A' }, { label: 'B' }] }] };
    p.send({ t: 'session', session: session('s1', { state: 'waiting', pending: perm as Session['pending'] }) });
    p.send({ t: 'session', session: session('s2', { state: 'waiting', pending: q as Session['pending'] }) });
    p.send({ t: 'session', session: session('s3', { state: 'waiting', pending: { ...perm, options: [{ n: 12, label: 'x' }] } as Session['pending'] }) });
    const pend = v.conn.take().map((m) => (m.t === 'fwd' && m.msg.t === 'session' ? m.msg.session.pending : 'other'));
    expect(pend).toEqual([perm, q, { kind: 'permission', key: 'pk', tool: 'Bash', summary: 'Bash: ls' }]);
  });
});

describe('launchers and spawn', () => {
  const launchers = [
    { cmd: 'ccc', agent: 'claude' },
    { cmd: 'codex', agent: 'codex' },
    { cmd: 'agy' },
  ];
  function ready(control = true, ls: unknown = launchers) {
    const env = setup();
    const conn = new FakeConn();
    const link = env.relay.connectProducer('user_a', conn);
    const send = (m: unknown) => link.onMessage(JSON.stringify(m));
    send({ ...hello('dev1', 'env1', control), launchers: ls });
    send({ t: 'tree', workspaces: [{ id: 'ws1', name: 'W', panes: [] }] });
    send({ t: 'session', session: session('s1') });
    const v = connectViewer(env.relay);
    conn.take();
    return { ...env, p: { conn, link, send }, v };
  }
  const spawn = (id: string, over: Record<string, unknown> = {}) => ({
    t: 'cmd',
    id,
    producerId: 'dev1:env1',
    sessionId: '',
    action: 'spawn',
    workspaceId: 'ws1',
    launcher: 'ccc',
    ...over,
  });

  it('takes launchers in any script and leaves out only the bad ones', () => {
    const { v } = ready(true, [{ cmd: 'ппп', agent: 'antigravity' }, { cmd: 'rm -rf /' }, { cmd: 'ccc', agent: 'claude' }, 'x']);
    const [snap] = v.conn.take();
    if (snap.t !== 'snapshot') throw new Error('snapshot first');
    expect(snap.producers[0].launchers).toEqual([{ cmd: 'ппп', agent: 'antigravity' }, { cmd: 'ccc', agent: 'claude' }]);
  });

  it('keeps launchers from hello in the snapshot and forwards them', () => {
    const { v, p } = ready();
    const [snap] = v.conn.take();
    if (snap.t !== 'snapshot') throw new Error('snapshot first');
    expect(snap.producers[0].launchers).toEqual(launchers);
    // A repeated hello on the same socket replaces the list.
    p.send({ ...hello(), launchers: [{ cmd: 'claude', agent: 'claude' }] });
    const [fwd] = v.conn.take();
    expect(fwd).toMatchObject({ t: 'fwd', msg: { t: 'hello', launchers: [{ cmd: 'claude' }] } });
  });

  it('a hello with a malformed launcher list (or only bad entries) has none and stays connected', () => {
    for (const ls of [null, [{ cmd: 'rm -rf /' }], [{ cmd: '' }], Array.from({ length: 51 }, (_, i) => ({ cmd: `c${i}` })), 'ccc']) {
      const { v, p } = ready(true, ls);
      expect(p.conn.closed).toBeNull();
      const [snap] = v.conn.take();
      if (snap.t !== 'snapshot') throw new Error('snapshot first');
      expect(snap.producers[0].launchers ?? []).toEqual([]);
      v.send(spawn('c1'));
      expect(v.conn.last()).toEqual({ t: 'cmdResult', id: 'c1', ok: false, error: 'unknown_launcher' });
      expect(p.conn.take()).toEqual([]);
    }
    // Exactly 50 valid launchers are fine.
    const { v } = ready(true, Array.from({ length: 50 }, (_, i) => ({ cmd: `c-${i}.x_y` })));
    const [snap] = v.conn.take();
    if (snap.t !== 'snapshot') throw new Error('snapshot first');
    expect(snap.producers[0].launchers).toHaveLength(50);
  });

  it('forwards close with only its pane (whether the tree has it is the window\'s call)', () => {
    const { p, v } = ready();
    v.conn.take();
    p.conn.take();
    v.send({ t: 'cmd', id: 'c1', producerId: 'dev1:env1', sessionId: 's1', action: 'close', paneId: 'pane1' });
    expect(p.conn.take()).toEqual([{ t: 'cmd', id: 'r1', sessionId: '', action: 'close', paneId: 'pane1' }]);
    v.send({ t: 'cmd', id: 'c3', producerId: 'dev1:env1', sessionId: '', action: 'close' });
    expect(v.conn.take()).toEqual([{ t: 'cmdResult', id: 'c3', ok: false, error: 'unknown_pane' }]);
    expect(p.conn.take()).toEqual([]);
  });

  it('forwards spawn with a relay id and an empty sessionId, and routes the result back', () => {
    const { p, v } = ready();
    v.conn.take();
    v.send(spawn('c1'));
    expect(p.conn.take()).toEqual([{ t: 'cmd', id: 'r1', sessionId: '', action: 'spawn', workspaceId: 'ws1', launcher: 'ccc' }]);
    p.send({ t: 'cmdResult', id: 'r1', ok: true });
    expect(v.conn.take()).toEqual([{ t: 'cmdResult', id: 'c1', ok: true }]);
    // Whatever sessionId the viewer sent, the producer gets an empty one and the subagent rule does not apply.
    p.send({ t: 'session', session: session('p1/a1', { parentId: 's1', taskId: 't1' }) });
    v.send(spawn('c2', { sessionId: 'p1/a1', launcher: 'agy' }));
    expect(p.conn.take()).toEqual([{ t: 'cmd', id: 'r2', sessionId: '', action: 'spawn', workspaceId: 'ws1', launcher: 'agy' }]);
  });

  it('refuses unknown launchers and a missing workspace without forwarding', () => {
    const { p, v } = ready();
    v.conn.take();
    v.send(spawn('a', { launcher: 'bash' }));
    v.send(spawn('b', { launcher: undefined }));
    v.send(spawn('d', { workspaceId: undefined }));
    v.send(spawn('e', { launcher: 'CCC' }));
    expect(v.conn.take()).toEqual([
      { t: 'cmdResult', id: 'a', ok: false, error: 'unknown_launcher' },
      { t: 'cmdResult', id: 'b', ok: false, error: 'unknown_launcher' },
      { t: 'cmdResult', id: 'd', ok: false, error: 'unknown_workspace' },
      { t: 'cmdResult', id: 'e', ok: false, error: 'unknown_launcher' },
    ]);
    expect(p.conn.take()).toEqual([]);
    // Whether the workspace exists is the window's call.
    v.send(spawn('f', { workspaceId: 'nope' }));
    expect(p.conn.take()).toHaveLength(1);
  });

  it('gates spawn like other commands: control, online, rate limit, timeout', () => {
    const off = ready(false);
    off.v.conn.take();
    off.v.send(spawn('c1'));
    expect(off.v.conn.last()).toMatchObject({ t: 'cmdResult', id: 'c1', ok: false, error: expect.stringContaining('control') });
    expect(off.p.conn.take()).toEqual([]);

    const { p, v, relay, advance } = ready();
    v.conn.take();
    for (let i = 0; i < 10; i++) v.send(spawn(`s${i}`));
    expect(p.conn.take()).toHaveLength(10);
    v.send(spawn('s10'));
    expect(p.conn.take()).toEqual([]);
    expect(v.conn.last()).toMatchObject({ id: 's10', ok: false, error: expect.stringContaining('rate') });
    v.conn.take();
    advance(30_000);
    relay.sweep();
    expect(v.conn.take()).toHaveLength(10);
    v.send(spawn('t1'));
    p.conn.take();
    p.link.onClose();
    expect(v.conn.take().find((m) => m.t === 'cmdResult')).toMatchObject({ id: 't1', ok: false });
    v.send(spawn('t2'));
    expect(v.conn.last()).toMatchObject({ id: 't2', ok: false, error: expect.stringContaining('offline') });
  });

  it('keeps sessionId required for the other actions', () => {
    const { p, v } = ready();
    v.conn.take();
    v.send({ t: 'cmd', id: 'c1', producerId: 'dev1:env1', sessionId: '', action: 'prompt', text: 'hi' });
    expect(v.conn.last()).toEqual({ t: 'cmdResult', id: 'c1', ok: false, error: 'unknown session' });
    expect(p.conn.take()).toEqual([]);
  });
});

describe('slash commands', () => {
  const cmds = [
    { name: 'compact', description: 'Compact the conversation', source: 'builtin', args: '[instructions]' },
    { name: 'review', source: 'builtin' },
    { name: 'tools:lint', description: 'Lint', source: 'plugin' },
  ];
  function ready() {
    const { relay } = setup();
    const p = connectProducer(relay);
    const v = connectViewer(relay);
    v.conn.take();
    return { relay, p, v };
  }
  const resumable = [
    { id: 'old-1', title: 'Fix the login redirect', updatedAt: 1_700_000_000_000, prompts: 4 },
    { id: 'old-2', title: '', updatedAt: 1_699_000_000_000 },
  ];

  it('forwards each list as it is, with its resumable list; nothing is kept', () => {
    const { relay, p, v } = ready();
    p.send({ t: 'commands', sessionId: 'p1', commands: cmds, resumable });
    p.send({ t: 'commands', sessionId: 's2', commands: [] });
    expect(v.conn.take()).toEqual([
      { t: 'fwd', producerId: 'dev1:env1', msg: { t: 'commands', sessionId: 'p1', commands: cmds, resumable } },
      { t: 'fwd', producerId: 'dev1:env1', msg: { t: 'commands', sessionId: 's2', commands: [] } },
    ]);
    const snap = connectViewer(relay).conn.last();
    if (snap.t !== 'snapshot') throw new Error('snapshot first');
    expect(snap.producers[0].commands).toBeUndefined();
    expect(snap.producers[0].resumable).toBeUndefined();
  });

  it('drops invalid lists', () => {
    const { p, v } = ready();
    p.send({ t: 'commands', sessionId: 'p1', commands: Array.from({ length: 301 }, (_, i) => ({ name: `c${i}`, source: 'user' })) });
    p.send({ t: 'commands', sessionId: 'p1', commands: [{ name: '', source: 'user' }] });
    p.send({ t: 'commands', sessionId: 'p1', commands: [{ name: 'x' }] });
    p.send({ t: 'commands', sessionId: 'p1', commands: [{ name: 'x', source: 'user', description: 'd'.repeat(1025) }] });
    expect(v.conn.take()).toEqual([]);
    expect(p.conn.closed).toBeNull();
    p.send({ t: 'commands', sessionId: 'p1', commands: Array.from({ length: 300 }, (_, i) => ({ name: `c${i}`, source: 'user' })) });
    expect(v.conn.take()).toHaveLength(1);
  });

  it('drops a malformed resumable list but keeps the commands', () => {
    const { p, v } = ready();
    const bad = [
      Array.from({ length: 51 }, (_, i) => ({ id: `r${i}`, title: 't', updatedAt: 1 })),
      [{ id: '', title: 't', updatedAt: 1 }],
      [{ id: 'x'.repeat(513), title: 't', updatedAt: 1 }],
      [{ id: 'r', title: 't'.repeat(1025), updatedAt: 1 }],
      [{ id: 'r', title: 't' }],
      [{ id: 'r', title: 't', updatedAt: '1' }],
      [{ id: 'r', title: 't', updatedAt: 1, prompts: -1 }],
      [{ id: 'r', title: 't', updatedAt: 1, prompts: 1.5 }],
      { id: 'r' },
      'nope',
    ];
    for (const r of bad) {
      p.send({ t: 'commands', sessionId: 'p1', commands: cmds, resumable: r });
      const [fwd] = v.conn.take();
      expect(fwd).toEqual({ t: 'fwd', producerId: 'dev1:env1', msg: { t: 'commands', sessionId: 'p1', commands: cmds } });
    }
    expect(p.conn.closed).toBeNull();
    const max = Array.from({ length: 50 }, (_, i) => ({ id: `r${i}`.padEnd(512, 'x'), title: 't'.repeat(1024), updatedAt: i, prompts: 0 }));
    p.send({ t: 'commands', sessionId: 'p1', commands: cmds, resumable: max });
    const [fwd] = v.conn.take();
    expect(fwd.t === 'fwd' && fwd.msg.t === 'commands' && fwd.msg.resumable).toHaveLength(50);
  });
});

describe('workspace management and listDir', () => {
  const PID = 'dev1:env1';
  function ready(control = true, opts: ConstructorParameters<typeof Relay>[0] = {}) {
    const env = setup(opts);
    const p = connectProducer(env.relay, 'user_a', 'dev1', 'env1', control);
    p.send({
      t: 'tree',
      workspaces: [
        { id: 'ws1', name: 'W1', cwd: '/home/u/w1', panes: [{ id: 'pane1', title: 'claude', sessionIds: ['s1'] }], active: true },
        { id: 'ws2', name: 'W2', panes: [] },
      ],
    });
    p.send({ t: 'session', session: session('s1') });
    const v = connectViewer(env.relay);
    v.conn.take();
    p.conn.take();
    return { ...env, p, v };
  }
  const cmd = (id: string, action: string, over: Record<string, unknown> = {}) => ({ t: 'cmd', id, producerId: PID, sessionId: '', action, ...over });

  it('keeps active on the tree; anything but true reads as absent and keeps the tree', () => {
    const { p, v } = ready();
    p.send({ t: 'tree', workspaces: [{ id: 'ws1', name: 'W1', panes: [], active: true }] });
    const [kept] = v.conn.take();
    expect(kept.t === 'fwd' && kept.msg.t === 'tree' && kept.msg.workspaces[0].active).toBe(true);
    p.send({ t: 'tree', workspaces: [{ id: 'ws1', name: 'W1', panes: [], active: false }, { id: 'ws2', name: 'W2', panes: [], active: 'yes' }] });
    expect(p.conn.closed).toBeNull();
    const [fwd] = v.conn.take();
    expect(fwd).toEqual({ t: 'fwd', producerId: PID, msg: { t: 'tree', workspaces: [{ id: 'ws1', name: 'W1', panes: [] }, { id: 'ws2', name: 'W2', panes: [] }] } });
  });

  it('forwards each action with a relay id, an empty sessionId and only its own fields', () => {
    const { p, v } = ready();
    v.send(cmd('a', 'wsCreate', { name: 'New', cwd: '~/src', workspaceId: 'ws1', paneId: 'pane1', text: 'x', path: '/p' }));
    v.send(cmd('b', 'wsCreate'));
    v.send(cmd('c', 'wsRename', { sessionId: 's1', workspaceId: 'ws1', name: 'Renamed', cwd: '/x' }));
    v.send(cmd('d', 'wsFolder', { workspaceId: 'ws2', cwd: '/abs/dir', name: 'n' }));
    v.send(cmd('e', 'wsClose', { workspaceId: 'ws2', launcher: 'ccc' }));
    v.send(cmd('f', 'wsActivate', { workspaceId: 'ws2' }));
    v.send(cmd('g', 'listDir', { path: '~/projects', workspaceId: 'ws1' }));
    v.send(cmd('h', 'listDir'));
    expect(v.conn.take()).toEqual([]);
    expect(p.conn.take()).toEqual([
      { t: 'cmd', id: 'r1', sessionId: '', action: 'wsCreate', name: 'New', cwd: '~/src' },
      { t: 'cmd', id: 'r2', sessionId: '', action: 'wsCreate' },
      { t: 'cmd', id: 'r3', sessionId: '', action: 'wsRename', workspaceId: 'ws1', name: 'Renamed' },
      { t: 'cmd', id: 'r4', sessionId: '', action: 'wsFolder', workspaceId: 'ws2', cwd: '/abs/dir' },
      { t: 'cmd', id: 'r5', sessionId: '', action: 'wsClose', workspaceId: 'ws2' },
      { t: 'cmd', id: 'r6', sessionId: '', action: 'wsActivate', workspaceId: 'ws2' },
      { t: 'cmd', id: 'r7', sessionId: '', action: 'listDir', path: '~/projects' },
      { t: 'cmd', id: 'r8', sessionId: '', action: 'listDir' },
    ]);
  });

  it('refuses a missing workspace id, name or folder without forwarding (an unknown id is the window\'s call)', () => {
    const { p, v } = ready(true, { rateLimit: { count: 100, windowMs: 10_000 } });
    for (const action of ['wsRename', 'wsFolder', 'wsClose', 'wsActivate']) {
      v.send(cmd(`${action}-y`, action, { name: 'N', cwd: '/d' }));
    }
    v.send(cmd('n1', 'wsRename', { workspaceId: 'ws1' }));
    v.send(cmd('n2', 'wsRename', { workspaceId: 'ws1', name: '   ' }));
    v.send(cmd('f1', 'wsFolder', { workspaceId: 'ws1' }));
    v.send(cmd('f2', 'wsFolder', { workspaceId: 'ws1', cwd: '' }));
    const errs = v.conn.take().map((m) => (m.t === 'cmdResult' ? [m.id, m.error] : null));
    expect(errs).toEqual([
      ...['wsRename', 'wsFolder', 'wsClose', 'wsActivate'].map((a) => [`${a}-y`, 'unknown_workspace']),
      ['n1', 'bad_name'],
      ['n2', 'bad_name'],
      ['f1', 'bad_folder'],
      ['f2', 'bad_folder'],
    ]);
    expect(p.conn.take()).toEqual([]);
    v.send(cmd('k', 'wsActivate', { workspaceId: 'nope' }));
    expect(p.conn.take()).toHaveLength(1);
  });

  it('enforces the field limits: name 100, cwd and path 4096', () => {
    const { p, v } = ready();
    v.send(cmd('a', 'wsCreate', { name: 'n'.repeat(100), cwd: '/'.padEnd(4096, 'd') }));
    v.send(cmd('b', 'listDir', { path: '/'.padEnd(4096, 'd') }));
    expect(p.conn.take()).toHaveLength(2);
    v.send(cmd('c', 'wsCreate', { name: 'n'.repeat(101) }));
    v.send(cmd('d', 'wsRename', { workspaceId: 'ws1', name: 'n'.repeat(101) }));
    v.send(cmd('e', 'wsFolder', { workspaceId: 'ws1', cwd: '/'.padEnd(4097, 'd') }));
    v.send(cmd('f', 'listDir', { path: '/'.padEnd(4097, 'd') }));
    v.send(cmd('g', 'wsCreate', { name: 5 }));
    v.send(cmd('h', 'wsMove', { workspaceId: 'ws1' }));
    expect(p.conn.take()).toEqual([]);
    const out = v.conn.take();
    expect(out.map((m) => (m.t === 'cmdResult' ? m.id : null))).toEqual(['c', 'd', 'e', 'f', 'g', 'h']);
    expect(out.every((m) => m.t === 'cmdResult' && !m.ok)).toBe(true);
  });

  it('passes the listing and the new workspace id through to the viewer', () => {
    const { p, v } = ready();
    v.send(cmd('c1', 'listDir', { path: '~' }));
    v.send(cmd('c2', 'wsCreate', { cwd: '~/a' }));
    v.send(cmd('c3', 'wsActivate', { workspaceId: 'ws2' }));
    const listing = { path: '/home/u', parent: '/home', home: '/home/u', dirs: ['a', 'B', 'c'], truncated: true };
    p.send({ t: 'cmdResult', id: 'r1', ok: true, data: listing });
    p.send({ t: 'cmdResult', id: 'r2', ok: true, data: { workspaceId: 'ws9' } });
    p.send({ t: 'cmdResult', id: 'r3', ok: true });
    expect(v.conn.take()).toEqual([
      { t: 'cmdResult', id: 'c1', ok: true, data: listing },
      { t: 'cmdResult', id: 'c2', ok: true, data: { workspaceId: 'ws9' } },
      { t: 'cmdResult', id: 'c3', ok: true },
    ]);
    // The largest listing allowed: 1000 names of 1024 chars (a frame of about 1 MB is the socket's own limit).
    v.send(cmd('c4', 'listDir'));
    const big = { path: '/', home: '/home/u', dirs: Array.from({ length: 1000 }, (_, i) => `d${i}`) };
    p.send({ t: 'cmdResult', id: 'r4', ok: true, data: big });
    expect(v.conn.last()).toEqual({ t: 'cmdResult', id: 'c4', ok: true, data: big });
    // An error with no data stays as it was.
    v.send(cmd('c5', 'listDir', { path: '/nope' }));
    p.send({ t: 'cmdResult', id: 'r5', ok: false, error: 'bad_folder' });
    expect(v.conn.last()).toEqual({ t: 'cmdResult', id: 'c5', ok: false, error: 'bad_folder' });
  });

  it('drops malformed data but still delivers the result', () => {
    const { p, v } = ready();
    const bad = [
      { path: '/', home: '/h', dirs: Array.from({ length: 1001 }, (_, i) => `d${i}`) },
      { path: '/', home: '/h', dirs: ['x'.repeat(1025)] },
      { path: '/'.padEnd(4097, 'p'), home: '/h', dirs: [] },
      { path: '/', dirs: [] },
      { path: '/', home: '/h', dirs: [], truncated: false },
      { workspaceId: '' },
      'listing',
      [1, 2],
    ];
    bad.forEach((data, i) => {
      v.send(cmd(`c${i}`, 'listDir'));
      p.send({ t: 'cmdResult', id: `r${i + 1}`, ok: true, data });
      expect(v.conn.take()).toEqual([{ t: 'cmdResult', id: `c${i}`, ok: true }]);
    });
    expect(p.conn.closed).toBeNull();
  });

  it('gates the new actions like spawn: control, online, unknown window', () => {
    const off = ready(false);
    off.v.send(cmd('a', 'wsCreate'));
    off.v.send(cmd('b', 'listDir'));
    expect(off.v.conn.take()).toEqual([
      expect.objectContaining({ id: 'a', ok: false, error: expect.stringContaining('control') }),
      expect.objectContaining({ id: 'b', ok: false, error: expect.stringContaining('control') }),
    ]);
    expect(off.p.conn.take()).toEqual([]);

    const { p, v } = ready();
    v.send({ ...cmd('c', 'listDir'), producerId: 'dev1:other' });
    expect(v.conn.take()).toEqual([{ t: 'cmdResult', id: 'c', ok: false, error: 'the window is offline' }]);
    v.send(cmd('d', 'wsActivate', { workspaceId: 'ws2' }));
    p.conn.take();
    p.link.onClose();
    expect(v.conn.take().find((m) => m.t === 'cmdResult')).toMatchObject({ id: 'd', ok: false });
    v.send(cmd('e', 'listDir'));
    v.send(cmd('f', 'wsRename', { workspaceId: 'ws1', name: 'x' }));
    expect(v.conn.take()).toEqual([
      expect.objectContaining({ id: 'e', ok: false, error: expect.stringContaining('offline') }),
      expect.objectContaining({ id: 'f', ok: false, error: expect.stringContaining('offline') }),
    ]);
  });

  it('times out a listing the window does not answer', () => {
    const { v, relay, advance } = ready();
    v.send(cmd('a', 'listDir'));
    advance(30_000);
    relay.sweep();
    expect(v.conn.take()).toEqual([{ t: 'cmdResult', id: 'a', ok: false, error: 'no answer from the window' }]);
  });

  it('gives listDir its own budget of 30 per 10 s, apart from the other commands', () => {
    const { p, v, advance } = ready();
    for (let i = 0; i < 30; i++) v.send(cmd(`l${i}`, 'listDir'));
    expect(p.conn.take()).toHaveLength(30);
    v.send(cmd('l30', 'listDir'));
    expect(v.conn.last()).toMatchObject({ id: 'l30', ok: false, error: expect.stringContaining('rate') });
    expect(p.conn.take()).toEqual([]);
    // Browsing used none of the general budget: 10 other commands still go.
    for (let i = 0; i < 10; i++) v.send(i % 2 ? cmd(`w${i}`, 'wsActivate', { workspaceId: 'ws2' }) : { t: 'cmd', id: `p${i}`, producerId: PID, sessionId: 's1', action: 'prompt', text: 'hi' });
    expect(p.conn.take()).toHaveLength(10);
    v.send(cmd('w10', 'wsCreate'));
    expect(v.conn.last()).toMatchObject({ id: 'w10', ok: false, error: expect.stringContaining('rate') });
    expect(p.conn.take()).toEqual([]);
    advance(10_000);
    v.send(cmd('l31', 'listDir'));
    v.send(cmd('w11', 'wsCreate'));
    expect(p.conn.take()).toHaveLength(2);
  });

  it('a full general budget leaves listDir alone', () => {
    const { p, v } = ready();
    for (let i = 0; i < 11; i++) v.send(cmd(`w${i}`, 'wsCreate'));
    expect(p.conn.take()).toHaveLength(10);
    expect(v.conn.last()).toMatchObject({ id: 'w10', ok: false });
    v.send(cmd('l', 'listDir'));
    expect(p.conn.take()).toEqual([{ t: 'cmd', id: 'r11', sessionId: '', action: 'listDir' }]);
  });

  it('takes its listDir budget from the options', () => {
    const { p, v } = ready(true, { listDirRateLimit: { count: 2, windowMs: 1000 } });
    for (let i = 0; i < 3; i++) v.send(cmd(`l${i}`, 'listDir'));
    expect(p.conn.take()).toHaveLength(2);
    expect(v.conn.last()).toMatchObject({ id: 'l2', ok: false, error: expect.stringContaining('rate') });
  });
});

describe('files', () => {
  const FILE = { path: '/w/out/a.png', name: 'a.png', size: 5, kind: 'image' };
  class Sink implements FileSink {
    size: number | null = null;
    chunks: Buffer[] = [];
    ended = false;
    failed: [number, string] | null = null;
    release: (() => void) | null = null;
    hold = false;
    start(size: number) {
      this.size = size;
    }
    write(buf: Buffer) {
      this.chunks.push(buf);
      if (!this.hold) return Promise.resolve();
      return new Promise<void>((r) => (this.release = r));
    }
    end() {
      this.ended = true;
    }
    fail(status: number, error: string) {
      this.failed = [status, error];
    }
    get body() {
      return Buffer.concat(this.chunks).toString();
    }
  }
  const flush = () => new Promise((r) => setTimeout(r, 0));
  function ready(files = true) {
    const env = setup();
    const p = connectProducer(env.relay);
    if (files) p.send({ ...hello(), files: true });
    p.send({ t: 'session', session: session('s1') });
    p.send({ t: 'items', sessionId: 's1', items: [item(1, { files: [FILE] })] });
    p.conn.take();
    return { ...env, p };
  }
  const req = { producerId: 'dev1:env1', sessionId: 's1', path: FILE.path };
  const chunk = (id: string, offset: number, data: string, size = 5) => ({ t: 'cmdResult', id, ok: true, data: { size, offset, data: Buffer.from(data).toString('base64') } });

  it('pulls a listed file chunk by chunk, asking for the next once the last is written', async () => {
    const { relay, p } = ready();
    const sink = new Sink();
    sink.hold = true;
    relay.pullFile('user_a', req, sink);
    expect(p.conn.take()).toEqual([{ t: 'cmd', id: 'r1', sessionId: 's1', action: 'file', path: FILE.path, offset: 0 }]);
    p.send(chunk('r1', 0, 'abc'));
    expect(sink.size).toBe(5);
    await flush();
    expect(p.conn.take()).toEqual([]);
    sink.release?.();
    await flush();
    expect(p.conn.take()).toEqual([{ t: 'cmd', id: 'r2', sessionId: 's1', action: 'file', path: FILE.path, offset: 3 }]);
    sink.hold = false;
    p.send(chunk('r2', 3, 'de'));
    await flush();
    expect([sink.body, sink.ended, sink.failed]).toEqual(['abcde', true, null]);
    expect(relay.stats().rooms).toBe(1);
  });

  it('only from a window that allows it; the window checks the path', () => {
    const off = ready(false);
    const s1 = new Sink();
    off.relay.pullFile('user_a', req, s1);
    expect(s1.failed?.[0]).toBe(403);
    // Files off but attachments on: Lite decides (it serves only the session's own uploads).
    const up = ready(false);
    up.p.send({ ...hello(), uploads: true });
    up.p.conn.take();
    up.relay.pullFile('user_a', req, new Sink());
    expect(up.p.conn.take()).toEqual([{ t: 'cmd', id: 'r1', sessionId: 's1', action: 'file', path: FILE.path, offset: 0 }]);
    const { relay, p } = ready();
    // An unknown window is an offline one; another user's window is out of reach.
    for (const [user, over] of [['user_a', { producerId: 'x:y' }], ['user_b', {}]] as const) {
      const s = new Sink();
      relay.pullFile(user, { ...req, ...over }, s);
      expect(s.failed?.[0]).toBe(503);
    }
    expect(p.conn.take()).toEqual([]);
    // Whether the path is one an item of a main session lists is the window's call: its refusals map to statuses.
    for (const [error, status] of [['unknown_file', 404], ['unknown_session', 404], ['files_disabled', 403]] as const) {
      const s = new Sink();
      relay.pullFile('user_a', { ...req, path: '/etc/passwd' }, s);
      const [ask] = p.conn.take<{ id: string }>();
      p.send({ t: 'cmdResult', id: ask.id, ok: false, error });
      expect(s.failed).toEqual([status, error]);
    }
  });

  it("maps the window's refusals and catches a file that changes or lies", async () => {
    const { relay, p } = ready();
    const refused = new Sink();
    relay.pullFile('user_a', req, refused);
    p.send({ t: 'cmdResult', id: 'r1', ok: false, error: 'too_large' });
    expect(refused.failed).toEqual([413, 'too_large']);

    const changed = new Sink();
    relay.pullFile('user_a', req, changed);
    p.send(chunk('r2', 0, 'abc'));
    await flush();
    p.send(chunk('r3', 3, 'de', 9));
    expect(changed.failed?.[0]).toBe(502);

    const long = new Sink();
    relay.pullFile('user_a', req, long);
    p.send(chunk('r4', 0, 'abcdefgh'));
    expect(long.failed).toEqual([502, 'bad chunk']);
  });

  it('stops when the viewer leaves, the window goes offline or does not answer, and limits pulls at once', async () => {
    const { relay, p, advance } = ready();
    const left = new Sink();
    const cancel = relay.pullFile('user_a', req, left);
    cancel();
    p.send(chunk('r1', 0, 'abc'));
    await flush();
    expect([left.chunks.length, left.failed, p.conn.take().length]).toEqual([0, null, 1]);

    const sinks = [new Sink(), new Sink(), new Sink(), new Sink()];
    for (const s of sinks) relay.pullFile('user_a', req, s);
    expect(sinks[3].failed?.[0]).toBe(429);
    advance(31_000);
    relay.sweep();
    expect(sinks[0].failed?.[0]).toBe(504);

    const offline = new Sink();
    relay.pullFile('user_a', req, offline);
    p.link.onClose();
    expect(offline.failed?.[0]).toBe(503);
  });
});

describe('alerts', () => {
  const alertFrame = (over: Record<string, unknown> = {}) => ({
    t: 'alert',
    sessionId: 's1',
    workspaceId: 'ws1',
    kind: 'finished',
    title: 'Claude Code · Finished',
    subtitle: 'Main › splitgrid-rs',
    body: 'All green.',
    ...over,
  });

  function alerting(opts: ConstructorParameters<typeof Relay>[0] = {}) {
    const events: (AlertEvent & { user: string })[] = [];
    const s = setup({ onAlert: (user, a) => events.push({ user, ...a }), ...opts });
    return { ...s, events };
  }

  it('passes a window\'s alert on with the window, and never to viewers', () => {
    const { relay, events } = alerting();
    const p = connectProducer(relay);
    const v = connectViewer(relay);
    v.conn.take();
    p.send(alertFrame({ kind: 'permission', title: 'Claude Code · Permission needed' }));
    expect(events).toEqual([
      {
        user: 'user_a',
        producerId: 'dev1:env1',
        windowName: 'Main',
        alert: { t: 'alert', sessionId: 's1', workspaceId: 'ws1', kind: 'permission', title: 'Claude Code · Permission needed', subtitle: 'Main › splitgrid-rs', body: 'All green.' },
      },
    ]);
    expect(v.conn.take()).toEqual([]);
    // A malformed one is dropped, not the socket.
    p.send(alertFrame({ kind: 'dance' }));
    p.send(alertFrame({ sessionId: '' }));
    expect(events).toHaveLength(1);
    expect(p.conn.closed).toBeNull();
  });

  it('session frames alone never alert: Lite decides', () => {
    const { relay, events } = alerting();
    const p = connectProducer(relay);
    p.send({ t: 'session', session: session('s1', { state: 'working' }) });
    p.send({ t: 'session', session: session('s1', { state: 'done' }) });
    expect(events).toEqual([]);
  });

  it('waits while an app says it is in front, until it says otherwise or stops repeating it', () => {
    const { relay, events, advance } = alerting({ focusTtlMs: 60_000 });
    const p = connectProducer(relay);
    const v = connectViewer(relay);
    v.send({ t: 'focus', active: true });
    p.send(alertFrame());
    expect(events).toHaveLength(0);
    v.send({ t: 'focus', active: false });
    p.send(alertFrame());
    expect(events).toHaveLength(1);
    v.send({ t: 'focus', active: true });
    advance(60_000);
    p.send(alertFrame());
    expect(events).toHaveLength(2);
    // Another user's app in front changes nothing here.
    connectViewer(relay, 'user_b').send({ t: 'focus', active: true });
    p.send(alertFrame());
    expect(events).toHaveLength(3);
  });

  it('a viewer that closes no longer holds pushes back', () => {
    const { relay, events } = alerting();
    const p = connectProducer(relay);
    const v = connectViewer(relay);
    v.send({ t: 'focus', active: true });
    v.link.onClose();
    p.send(alertFrame());
    expect(events).toHaveLength(1);
  });
});

describe('ssh terminals', () => {
  const PID = 'dev1:env1';
  const CONNS = [{ id: 'conn-1', label: 'GPU box', address: 'root@gpu.local', group: 'ML' }];

  function ready(control = true) {
    const env = setup();
    const p = connectProducer(env.relay);
    p.send({ ...hello('dev1', 'env1', control), ssh: true, sshConnections: CONNS });
    const v1 = connectViewer(env.relay);
    const v2 = connectViewer(env.relay);
    p.conn.take();
    v1.conn.take();
    v2.conn.take();
    return { ...env, p, v1, v2 };
  }

  it('routes termOpen, targeted snapshot termData, live termData, termInput, termResize and termClose on disconnect', () => {
    const { p, v1, v2 } = ready();
    v1.send({ t: 'termOpen', producerId: PID, paneId: 'c-ssh1', cols: 48, rows: 30 });
    expect(p.conn.take()).toEqual([{ t: 'termOpen', viewerId: 'v1', paneId: 'c-ssh1', cols: 48, rows: 30 }]);

    // Targeted snapshot reaches only v1 (and strips viewerId).
    p.send({ t: 'termData', paneId: 'c-ssh1', viewerId: 'v1', reset: true, cols: 48, rows: 30, data: 'aGVsbG8=' });
    expect(v1.conn.take()).toEqual([{ t: 'termData', producerId: PID, paneId: 'c-ssh1', reset: true, cols: 48, rows: 30, data: 'aGVsbG8=' }]);
    expect(v2.conn.take()).toEqual([]);

    // Live output reaches only viewers with that pane open.
    p.send({ t: 'termData', paneId: 'c-ssh1', data: 'd29ybGQ=' });
    expect(v1.conn.take()).toEqual([{ t: 'termData', producerId: PID, paneId: 'c-ssh1', data: 'd29ybGQ=' }]);
    expect(v2.conn.take()).toEqual([]);

    // Input and resize (including 0×0 restore) forward while control is on.
    v1.send({ t: 'termInput', producerId: PID, paneId: 'c-ssh1', data: 'bHMK' });
    v1.send({ t: 'termResize', producerId: PID, paneId: 'c-ssh1', cols: 0, rows: 0 });
    expect(p.conn.take()).toEqual([
      { t: 'termInput', paneId: 'c-ssh1', data: 'bHMK' },
      { t: 'termResize', viewerId: 'v1', paneId: 'c-ssh1', cols: 0, rows: 0 },
    ]);

    // Closing viewer socket automatically sends termClose so Lite restores Mac size.
    v1.link.onClose();
    expect(p.conn.take()).toContainEqual({ t: 'termClose', viewerId: 'v1', paneId: 'c-ssh1' });
  });

  it('blocks termInput, termResize and initial cols/rows when control is off', () => {
    const { p, v1 } = ready(false);
    v1.send({ t: 'termOpen', producerId: PID, paneId: 'c-ssh1', cols: 48, rows: 30 });
    v1.send({ t: 'termInput', producerId: PID, paneId: 'c-ssh1', data: 'bHMK' });
    v1.send({ t: 'termResize', producerId: PID, paneId: 'c-ssh1', cols: 50, rows: 25 });
    expect(p.conn.take()).toEqual([{ t: 'termOpen', viewerId: 'v1', paneId: 'c-ssh1' }]);
  });

  it('gates spawnSsh and sshReconnect commands and passes paneId back', () => {
    const { p, v1 } = ready(true);
    v1.send({ t: 'cmd', id: 's1', producerId: PID, sessionId: '', action: 'spawnSsh', workspaceId: 'ws1', connectionId: 'conn-1' });
    v1.send({ t: 'cmd', id: 's2', producerId: PID, sessionId: '', action: 'spawnSsh', workspaceId: 'ws1', connectionId: 'nope' });
    v1.send({ t: 'cmd', id: 's3', producerId: PID, sessionId: '', action: 'sshReconnect', paneId: 'c-ssh1' });
    expect(p.conn.take()).toEqual([
      { t: 'cmd', id: 'r1', sessionId: '', action: 'spawnSsh', workspaceId: 'ws1', connectionId: 'conn-1' },
      { t: 'cmd', id: 'r3', sessionId: '', action: 'sshReconnect', paneId: 'c-ssh1' },
    ]);
    expect(v1.conn.take()).toEqual([{ t: 'cmdResult', id: 's2', ok: false, error: 'unknown_connection' }]);
    p.send({ t: 'cmdResult', id: 'r1', ok: true, data: { paneId: 'c-new' } });
    expect(v1.conn.take()).toEqual([{ t: 'cmdResult', id: 's1', ok: true, data: { paneId: 'c-new' } }]);
  });
});

describe('pushRegister and pushUnregister', () => {
  const APNS_HEX = 'A'.repeat(64);
  const FCM_TOKEN = 'fcmToken_AbCdEf0123456789:APA91bHun4MxP5egoKMwt2KZFBaFUH-1RYqx';

  it('accepts APNs (default platform) and FCM registration/unregistration frames and validates tokens', () => {
    const registered: Array<{ user: string; device: PushRegisterEvent }> = [];
    const unregistered: Array<{ user: string; device: PushUnregisterEvent }> = [];
    const logs: string[] = [];
    const { relay } = setup({
      log: (m) => logs.push(m),
      onPushRegister: (user, device) => registered.push({ user, device }),
      onPushUnregister: (user, device) => unregistered.push({ user, device }),
    });
    const v = connectViewer(relay, 'user_a');

    // Backward-compatible APNs without platform: defaults to apns, lowercases token, defaults env to production.
    v.send({ t: 'pushRegister', token: APNS_HEX });
    v.send({ t: 'pushRegister', platform: 'apns', token: APNS_HEX, env: 'sandbox' });
    // FCM without env: preserves case sensitivity.
    v.send({ t: 'pushRegister', platform: 'fcm', token: FCM_TOKEN });
    // Unregister both platforms.
    v.send({ t: 'pushUnregister', token: APNS_HEX });
    v.send({ t: 'pushUnregister', platform: 'fcm', token: FCM_TOKEN });

    expect(registered).toEqual([
      { user: 'user_a', device: { platform: 'apns', token: APNS_HEX.toLowerCase(), env: 'production' } },
      { user: 'user_a', device: { platform: 'apns', token: APNS_HEX.toLowerCase(), env: 'sandbox' } },
      { user: 'user_a', device: { platform: 'fcm', token: FCM_TOKEN } },
    ]);
    expect(unregistered).toEqual([
      { user: 'user_a', device: { platform: 'apns', token: APNS_HEX.toLowerCase() } },
      { user: 'user_a', device: { platform: 'fcm', token: FCM_TOKEN } },
    ]);

    // Invalid payloads are rejected cleanly without closing the socket.
    const bad = [
      { t: 'pushRegister', token: 'not-hex' },
      { t: 'pushRegister', platform: 'apns', token: FCM_TOKEN },
      { t: 'pushRegister', platform: 'apns', token: APNS_HEX, env: 'staging' },
      { t: 'pushRegister', platform: 'fcm', token: 'short' },
      { t: 'pushRegister', platform: 'fcm', token: 'token with spaces inside 12345' },
      { t: 'pushRegister', platform: 'web', token: FCM_TOKEN },
      { t: 'pushUnregister', platform: 'fcm', token: 'short' },
      { t: 'pushUnregister', token: 'bad' },
    ];
    for (const m of bad) v.send(m);
    expect(registered).toHaveLength(3);
    expect(unregistered).toHaveLength(2);
    expect(logs.length).toBe(bad.length);
    expect(v.conn.closed).toBeNull();
  });
});

describe('mutes synchronization', () => {
  it('delivers initial mutes right after snapshot (viewers) and right after hello (producers)', () => {
    const store = new PushStore(null);
    store.setMuteAll('user_a', true);
    store.setMuted('user_a', 'workspace', 'dev1:env1', 'ws1', true);
    store.setMuted('user_a', 'session', 'dev1:env1', 's1', true);
    const expected = {
      t: 'mutes',
      all: true,
      workspaces: [{ producerId: 'dev1:env1', workspaceId: 'ws1' }],
      sessions: [{ producerId: 'dev1:env1', sessionId: 's1' }],
    };

    const { relay } = setup({
      getMutes: (u) => store.mutes(u),
      onProducerMuteSet: (u, pid, msg) => applyProducerMuteSet(store, u, pid, msg),
    });

    const p = connectProducer(relay, 'user_a');
    expect(p.conn.take()).toEqual([expected]);

    // A repeated hello on the same socket does not resend mutes.
    p.send({ ...hello(), envName: 'Renamed' });
    expect(p.conn.take()).toEqual([]);

    const v = connectViewer(relay, 'user_a');
    const frames = v.conn.take();
    expect(frames[0].t).toBe('snapshot');
    expect(frames[1]).toEqual(expected);

    // Another user gets their own (empty) mute state.
    const vb = connectViewer(relay, 'user_b');
    expect(vb.conn.take()[1]).toEqual({ t: 'mutes', all: false, workspaces: [], sessions: [] });
  });

  it('handles producer muteSet (all and workspace), updates store, and broadcasts to all viewers and producers in the room', () => {
    const store = new PushStore(null);
    const { relay } = setup({
      getMutes: (u) => store.mutes(u),
      onProducerMuteSet: (u, pid, msg) => applyProducerMuteSet(store, u, pid, msg),
    });

    const p1 = connectProducer(relay, 'user_a', 'dev1', 'env1');
    const p2 = connectProducer(relay, 'user_a', 'dev2', 'env2');
    const pb = connectProducer(relay, 'user_b', 'dev1', 'env1');
    const v1 = connectViewer(relay, 'user_a');
    const v2 = connectViewer(relay, 'user_a');
    const vb = connectViewer(relay, 'user_b');
    p1.conn.take();
    p2.conn.take();
    pb.conn.take();
    v1.conn.take();
    v2.conn.take();
    vb.conn.take();

    // Producer 1 mutes all notifications.
    p1.send({ t: 'muteSet', kind: 'all', muted: true });
    const afterAll = { t: 'mutes', all: true, workspaces: [], sessions: [] };
    expect(store.mutes('user_a')).toEqual({ all: true, workspaces: [], sessions: [] });
    expect(v1.conn.take()).toEqual([afterAll]);
    expect(v2.conn.take()).toEqual([afterAll]);
    expect(p1.conn.take()).toEqual([afterAll]);
    expect(p2.conn.take()).toEqual([afterAll]);
    expect(vb.conn.take()).toEqual([]);
    expect(pb.conn.take()).toEqual([]);

    // Producer 2 mutes one of its workspaces; producerId is stamped from p2's hello.
    p2.send({ t: 'muteSet', kind: 'workspace', workspaceId: 'ws-alpha', muted: true });
    const afterWs = { t: 'mutes', all: true, workspaces: [{ producerId: 'dev2:env2', workspaceId: 'ws-alpha' }], sessions: [] };
    expect(store.mutes('user_a')).toEqual({ all: true, workspaces: [{ producerId: 'dev2:env2', workspaceId: 'ws-alpha' }], sessions: [] });
    expect(v1.conn.take()).toEqual([afterWs]);
    expect(v2.conn.take()).toEqual([afterWs]);
    expect(p1.conn.take()).toEqual([afterWs]);
    expect(p2.conn.take()).toEqual([afterWs]);

    // Producer 2 unmutes its workspace and Producer 1 unmutes all.
    p2.send({ t: 'muteSet', kind: 'workspace', workspaceId: 'ws-alpha', muted: false });
    p1.send({ t: 'muteSet', kind: 'all', muted: false });
    const finalMutes = { t: 'mutes', all: false, workspaces: [], sessions: [] };
    expect(v1.conn.take().at(-1)).toEqual(finalMutes);
    expect(p2.conn.take().at(-1)).toEqual(finalMutes);
    expect(store.mutes('user_a')).toEqual({ all: false, workspaces: [], sessions: [] });
  });

  it('broadcasts PUT /api/push/mute updates via broadcastMutes to viewers and producers without leaking empty rooms', () => {
    const store = new PushStore(null);
    const { relay } = setup({ getMutes: (u) => store.mutes(u) });

    // Broadcasting to a user with no room is a no-op and does not allocate a room.
    relay.broadcastMutes('ghost', { all: true, workspaces: [], sessions: [] });
    expect(relay.stats().rooms).toBe(0);

    const p1 = connectProducer(relay, 'user_a', 'dev1', 'env1');
    const p2 = connectProducer(relay, 'user_a', 'dev2', 'env2');
    const v1 = connectViewer(relay, 'user_a');
    const vb = connectViewer(relay, 'user_b');
    p1.conn.take();
    p2.conn.take();
    v1.conn.take();
    vb.conn.take();

    const r = applyMuteRequest(store, 'user_a', { kind: 'all', muted: true });
    expect(r.ok).toBe(true);
    if (r.ok) relay.broadcastMutes('user_a', r.mutes);

    const frame = { t: 'mutes', all: true, workspaces: [], sessions: [] };
    expect(v1.conn.take()).toEqual([frame]);
    expect(p1.conn.take()).toEqual([frame]);
    expect(p2.conn.take()).toEqual([frame]);
    expect(vb.conn.take()).toEqual([]);
  });

  it('rejects malformed muteSet frames without closing the socket, and skips broadcast when callback returns null', () => {
    const logs: string[] = [];
    let calls = 0;
    const { relay } = setup({
      log: (m) => logs.push(m),
      onProducerMuteSet: () => {
        calls++;
        return null;
      },
    });
    const p = connectProducer(relay, 'user_a');
    const v = connectViewer(relay, 'user_a');
    p.conn.take();
    v.conn.take();

    const bad = [
      { t: 'muteSet', kind: 'all', muted: 'true' },
      { t: 'muteSet', kind: 'workspace', workspaceId: '', muted: true },
      { t: 'muteSet', kind: 'workspace', workspaceId: 'a\nb', muted: true },
      { t: 'muteSet', kind: 'workspace', workspaceId: 'x'.repeat(513), muted: true },
      { t: 'muteSet', kind: 'workspace', muted: true },
      { t: 'muteSet', kind: 'session', workspaceId: 's1', muted: true },
    ];
    for (const m of bad) p.send(m);
    expect(calls).toBe(0);
    expect(logs).toHaveLength(bad.length);
    expect(p.conn.closed).toBeNull();

    // Valid frame where callback returns null -> no broadcast.
    p.send({ t: 'muteSet', kind: 'workspace', workspaceId: 'w'.repeat(512), muted: true });
    expect(calls).toBe(1);
    expect(v.conn.take()).toEqual([]);
    expect(p.conn.take()).toEqual([]);
  });
});

describe('browser mirror', () => {
  it('routes browserOpen/browserFrame/browserAction/browserClose and cleans up on viewer disconnect', () => {
    const { relay } = setup();
    const p = connectProducer(relay, 'user_a');
    p.send({ ...hello(), control: true, browser: true });
    const v1 = connectViewer(relay, 'user_a');
    const v2 = connectViewer(relay, 'user_a');
    p.conn.take();
    v1.conn.take();
    v2.conn.take();

    // Viewer 1 opens browser pane b1.
    v1.send({ t: 'browserOpen', producerId: 'dev1:env1', paneId: 'b1', maxWidth: 960 });
    const openMsg = p.conn.take<{ t: string; viewerId: string; paneId: string; maxWidth?: number }>();
    expect(openMsg).toHaveLength(1);
    expect(openMsg[0]).toMatchObject({ t: 'browserOpen', paneId: 'b1', maxWidth: 960 });
    const viewer1Id = openMsg[0].viewerId;

    // Producer sends targeted frame -> only v1 gets it (v2 hasn't opened b1).
    p.send({
      t: 'browserFrame',
      paneId: 'b1',
      viewerId: viewer1Id,
      url: 'http://localhost:3000',
      title: 'App',
      loading: false,
      canBack: true,
      canForward: false,
      viewportWidth: 1200,
      viewportHeight: 800,
      imageWidth: 960,
      imageHeight: 640,
      mime: 'image/jpeg',
      data: Buffer.from('fake-jpeg').toString('base64'),
    });
    expect(v1.conn.take()).toEqual([
      {
        t: 'browserFrame',
        producerId: 'dev1:env1',
        paneId: 'b1',
        url: 'http://localhost:3000',
        title: 'App',
        loading: false,
        canBack: true,
        canForward: false,
        viewportWidth: 1200,
        viewportHeight: 800,
        imageWidth: 960,
        imageHeight: 640,
        mime: 'image/jpeg',
        data: Buffer.from('fake-jpeg').toString('base64'),
      },
    ]);
    expect(v2.conn.take()).toEqual([]);

    // Viewer 1 sends interactive click; viewer 2 cannot send actions without opening b1.
    v1.send({ t: 'browserAction', producerId: 'dev1:env1', paneId: 'b1', action: { kind: 'click', x: 0.5, y: 0.25 } });
    v2.send({ t: 'browserAction', producerId: 'dev1:env1', paneId: 'b1', action: { kind: 'reload' } });
    expect(p.conn.take()).toEqual([{ t: 'browserAction', viewerId: viewer1Id, paneId: 'b1', action: { kind: 'click', x: 0.5, y: 0.25 } }]);

    // Turning control off blocks browserAction.
    p.send({ t: 'control', control: false });
    v1.conn.take();
    v1.send({ t: 'browserAction', producerId: 'dev1:env1', paneId: 'b1', action: { kind: 'reload' } });
    expect(p.conn.take()).toEqual([]);

    // Disconnecting viewer 1 sends browserClose to producer.
    v1.link.onClose();
    expect(p.conn.take()).toEqual([{ t: 'browserClose', viewerId: viewer1Id, paneId: 'b1' }]);
  });
});


