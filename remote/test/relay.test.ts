import { describe, expect, it } from 'vitest';
import type { Item, Session, ToViewer } from '../lib/protocol';
import { CLOSE, Relay, type AlertEvent, type Conn, type FileSink } from '../lib/relay';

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
  v: 1,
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

function connectProducer(relay: Relay, user = 'user_a', deviceId = 'dev1', envId = 'env1', control = true) {
  const conn = new FakeConn();
  const link = relay.connectProducer(user, conn);
  const send = (m: unknown) => link.onMessage(JSON.stringify(m));
  send(hello(deviceId, envId, control));
  return { conn, link, send, pid: `${deviceId}:${envId}` };
}

function connectViewer(relay: Relay, user = 'user_a') {
  const conn = new FakeConn();
  const link = relay.connectViewer(user, conn);
  const send = (m: unknown) => link.onMessage(JSON.stringify(m));
  return { conn, link, send };
}

describe('snapshot and forwarding', () => {
  it('sends an empty snapshot first, then forwards producer messages', () => {
    const { relay } = setup();
    const v = connectViewer(relay);
    expect(v.conn.take()).toEqual([{ t: 'snapshot', producers: [] }]);
    const p = connectProducer(relay);
    p.send({ t: 'tree', workspaces: [{ id: 'ws1', name: 'W', panes: [{ id: 'pane1', title: 'T', sessionIds: ['s1'] }] }] });
    p.send({ t: 'session', session: session('s1') });
    const msgs = v.conn.take();
    expect(msgs.map((m) => (m.t === 'fwd' ? m.msg.t : m.t))).toEqual(['hello', 'tree', 'session']);
    expect(msgs.every((m) => m.t === 'fwd' && m.producerId === 'dev1:env1')).toBe(true);
  });

  it('a late viewer gets the full state in the snapshot, without items', () => {
    const { relay } = setup();
    const p = connectProducer(relay);
    p.send({ t: 'tree', workspaces: [{ id: 'ws1', name: 'W', panes: [] }] });
    p.send({ t: 'session', session: session('old', { updatedAt: 1 }) });
    p.send({ t: 'session', session: session('new', { updatedAt: 5 }) });
    p.send({ t: 'items', sessionId: 'new', reset: true, items: [item(1)] });
    const v = connectViewer(relay);
    const [snap] = v.conn.take();
    expect(snap.t).toBe('snapshot');
    if (snap.t !== 'snapshot') return;
    expect(snap.producers).toHaveLength(1);
    const ps = snap.producers[0];
    expect(ps).toMatchObject({ producerId: 'dev1:env1', deviceName: 'Test Mac', envName: 'Main', online: true, control: true });
    expect(ps.workspaces).toHaveLength(1);
    expect(ps.sessions.map((s) => s.id)).toEqual(['new', 'old']);
    expect(JSON.stringify(snap)).not.toContain('msg 1');
  });

  it('forwards and keeps a session\'s tasks; old producers without tasks stay valid', () => {
    const { relay } = setup();
    const p = connectProducer(relay);
    const tasks = [
      { id: 'b1', kind: 'shell', title: 'npm run dev', state: 'running', startedAt: 10, background: true },
      { id: 'c1', kind: 'subagent', title: 'Review (reviewer)', state: 'done', startedAt: 5, endedAt: 9 },
    ];
    p.send({ t: 'session', session: session('s1', { tasks }) });
    p.send({ t: 'session', session: session('s2') });
    const v = connectViewer(relay);
    const [snap] = v.conn.take();
    if (snap.t !== 'snapshot') throw new Error('snapshot first');
    const byId = Object.fromEntries(snap.producers[0].sessions.map((x) => [x.id, x]));
    expect(byId.s1.tasks).toEqual(tasks);
    expect(byId.s2.tasks).toBeUndefined();
    // An update without tasks replaces the list (the producer always sends the current one).
    p.send({ t: 'session', session: session('s1', { tasks: [{ ...tasks[0], state: 'killed', endedAt: 20 }] }) });
    const [fwd] = v.conn.take();
    expect(fwd.t === 'fwd' && fwd.msg.t === 'session' && fwd.msg.session.tasks?.[0].state).toBe('killed');
    // Unknown kinds and states pass as strings (forward compatible).
    p.send({ t: 'session', session: session('s1', { tasks: [{ id: 'w1', kind: 'workflow', title: 'Deploy', state: 'paused' }] }) });
    expect(v.conn.take()).toHaveLength(1);
  });

  it("keeps a session's model; sessions without one stay valid", () => {
    const { relay } = setup();
    const p = connectProducer(relay);
    p.send({ t: 'session', session: session('s1', { model: 'Opus 5.5' }) });
    p.send({ t: 'session', session: session('s2') });
    const v = connectViewer(relay);
    const [snap] = v.conn.take();
    if (snap.t !== 'snapshot') throw new Error('snapshot first');
    const byId = Object.fromEntries(snap.producers[0].sessions.map((x) => [x.id, x]));
    expect([byId.s1.model, byId.s2.model]).toEqual(['Opus 5.5', undefined]);
  });

  it('a malformed task list is dropped, not the session or the socket', () => {
    const { relay } = setup();
    const p = connectProducer(relay);
    const v = connectViewer(relay);
    v.conn.take();
    p.send({ t: 'session', session: { ...session('s1'), tasks: [{ id: 'x', kind: 'shell' }] } });
    p.send({ t: 'session', session: { ...session('s2'), tasks: 'nope' } });
    const msgs = v.conn.take();
    expect(msgs.map((m) => m.t === 'fwd' && m.msg.t === 'session' && m.msg.session.id)).toEqual(['s1', 's2']);
    expect(msgs.every((m) => m.t === 'fwd' && m.msg.t === 'session' && m.msg.session.tasks === undefined)).toBe(true);
    expect(p.conn.closed).toBeNull();
  });

  it('open returns the backlog', () => {
    const { relay } = setup();
    const p = connectProducer(relay);
    p.send({ t: 'session', session: session('s1') });
    p.send({ t: 'items', sessionId: 's1', reset: true, items: [item(1), item(2)] });
    p.send({ t: 'items', sessionId: 's1', items: [item(3)] });
    const v = connectViewer(relay);
    v.conn.take();
    v.send({ t: 'open', producerId: 'dev1:env1', sessionId: 's1' });
    expect(v.conn.take()).toEqual([{ t: 'backlog', producerId: 'dev1:env1', sessionId: 's1', items: [item(1), item(2), item(3)] }]);
    // Unknown session of a known producer: empty backlog. Unknown producer: nothing.
    v.send({ t: 'open', producerId: 'dev1:env1', sessionId: 'nope' });
    v.send({ t: 'open', producerId: 'x:y', sessionId: 's1' });
    expect(v.conn.take()).toEqual([{ t: 'backlog', producerId: 'dev1:env1', sessionId: 'nope', items: [] }]);
  });

  it('splits a large backlog into frames under the budget', () => {
    const { relay } = setup({ backlogFrameBytes: 2000 });
    const p = connectProducer(relay);
    p.send({ t: 'session', session: session('s1') });
    const items = Array.from({ length: 20 }, (_, i) => item(i, { text: 'x'.repeat(300) }));
    p.send({ t: 'items', sessionId: 's1', reset: true, items });
    const v = connectViewer(relay);
    v.conn.take();
    v.send({ t: 'open', producerId: 'dev1:env1', sessionId: 's1' });
    const frames = v.conn.take().filter((m) => m.t === 'backlog');
    expect(frames.length).toBeGreaterThan(1);
    expect(frames.every((f, i) => (i === 0 ? f.append === undefined : f.append === true))).toBe(true);
    expect(frames.flatMap((f) => f.items).map((i) => i.seq)).toEqual(items.map((i) => i.seq));
  });

  it('ignores items for sessions the producer has not announced', () => {
    const { relay } = setup();
    const p = connectProducer(relay);
    const v = connectViewer(relay);
    v.conn.take();
    p.send({ t: 'items', sessionId: 'ghost', items: [item(1)] });
    expect(v.conn.take()).toEqual([]);
  });
});

describe('backlog', () => {
  it('keeps at most 500 items, dropping the lowest seq', () => {
    const { relay } = setup();
    const p = connectProducer(relay);
    p.send({ t: 'session', session: session('s1') });
    p.send({ t: 'items', sessionId: 's1', reset: true, items: Array.from({ length: 300 }, (_, i) => item(i)) });
    p.send({ t: 'items', sessionId: 's1', items: Array.from({ length: 300 }, (_, i) => item(300 + i)) });
    const v = connectViewer(relay);
    v.send({ t: 'open', producerId: 'dev1:env1', sessionId: 's1' });
    const b = v.conn.last();
    if (b.t !== 'backlog') throw new Error('no backlog');
    expect(b.items).toHaveLength(500);
    expect(b.items[0].seq).toBe(100);
    expect(b.items.at(-1)!.seq).toBe(599);
  });

  it('upserts items by id, orders by seq, and reset replaces', () => {
    const { relay } = setup();
    const p = connectProducer(relay);
    p.send({ t: 'session', session: session('s1') });
    p.send({ t: 'items', sessionId: 's1', reset: true, items: [item(1), item(3)] });
    p.send({ t: 'items', sessionId: 's1', items: [item(2), item(3, { text: 'edited' })] });
    const v = connectViewer(relay);
    v.send({ t: 'open', producerId: 'dev1:env1', sessionId: 's1' });
    let b = v.conn.last();
    if (b.t !== 'backlog') throw new Error();
    expect(b.items.map((i) => [i.seq, i.text])).toEqual([
      [1, 'msg 1'],
      [2, 'msg 2'],
      [3, 'edited'],
    ]);
    p.send({ t: 'items', sessionId: 's1', reset: true, items: [item(9)] });
    v.send({ t: 'open', producerId: 'dev1:env1', sessionId: 's1' });
    b = v.conn.last();
    if (b.t !== 'backlog') throw new Error();
    expect(b.items.map((i) => i.seq)).toEqual([9]);
  });

  it('gone drops the session and its items', () => {
    const { relay } = setup();
    const p = connectProducer(relay);
    p.send({ t: 'session', session: session('s1') });
    p.send({ t: 'items', sessionId: 's1', reset: true, items: [item(1)] });
    const v = connectViewer(relay);
    v.conn.take();
    p.send({ t: 'gone', sessionId: 's1' });
    expect(v.conn.take()).toEqual([{ t: 'fwd', producerId: 'dev1:env1', msg: { t: 'gone', sessionId: 's1' } }]);
    v.send({ t: 'open', producerId: 'dev1:env1', sessionId: 's1' });
    expect(v.conn.last()).toEqual({ t: 'backlog', producerId: 'dev1:env1', sessionId: 's1', items: [] });
    const v2 = connectViewer(relay);
    const snap = v2.conn.last();
    if (snap.t !== 'snapshot') throw new Error();
    expect(snap.producers[0].sessions).toEqual([]);
  });
});

describe('subagent sessions', () => {
  const tasks = [{ id: 'toolu_1', kind: 'subagent', title: 'Explore (Explore)', state: 'running', startedAt: 3, sessionId: 'p1/a1' }];
  function withChild() {
    const { relay } = setup();
    const p = connectProducer(relay);
    p.send({ t: 'session', session: session('p1', { tasks }) });
    p.send({ t: 'session', session: session('p1/a1', { parentId: 'p1', taskId: 'toolu_1' }) });
    p.send({ t: 'session', session: session('p1/a2', { parentId: 'p1', taskId: 'toolu_2', state: 'done' }) });
    p.send({ t: 'session', session: session('other') });
    p.send({ t: 'items', sessionId: 'p1/a1', reset: true, items: [item(1)] });
    p.send({ t: 'items', sessionId: 'p1/a2', reset: true, items: [item(1)] });
    const v = connectViewer(relay);
    return { relay, p, v };
  }
  const goneIds = (msgs: ToViewer[]) => msgs.map((m) => (m.t === 'fwd' && m.msg.t === 'gone' ? m.msg.sessionId : `?${m.t}`));

  it('keeps parentId, taskId and the task sessionId; sessions without them stay valid', () => {
    const { v, p } = withChild();
    const [snap] = v.conn.take();
    if (snap.t !== 'snapshot') throw new Error('snapshot first');
    const byId = Object.fromEntries(snap.producers[0].sessions.map((x) => [x.id, x]));
    expect(byId['p1/a1']).toMatchObject({ parentId: 'p1', taskId: 'toolu_1' });
    expect(byId.p1.tasks?.[0].sessionId).toBe('p1/a1');
    expect(byId.other.parentId).toBeUndefined();
    expect(byId.other.taskId).toBeUndefined();
    p.send({ t: 'session', session: session('p1/a1', { parentId: 'p1', taskId: 'toolu_1', state: 'done' }) });
    const [fwd] = v.conn.take();
    expect(fwd.t === 'fwd' && fwd.msg.t === 'session' && fwd.msg.session.parentId).toBe('p1');
  });

  it("a parent's gone also drops its subagent sessions and their items, children first", () => {
    const { relay, p, v } = withChild();
    v.conn.take();
    p.send({ t: 'gone', sessionId: 'p1' });
    expect(goneIds(v.conn.take())).toEqual(['p1/a1', 'p1/a2', 'p1']);
    v.send({ t: 'open', producerId: 'dev1:env1', sessionId: 'p1/a1' });
    expect(v.conn.last()).toEqual({ t: 'backlog', producerId: 'dev1:env1', sessionId: 'p1/a1', items: [] });
    const snap = connectViewer(relay).conn.last();
    if (snap.t !== 'snapshot') throw new Error();
    expect(snap.producers[0].sessions.map((x) => x.id)).toEqual(['other']);
  });

  it('is idempotent when Lite sends the children gone first', () => {
    const { p, v } = withChild();
    v.conn.take();
    p.send({ t: 'gone', sessionId: 'p1/a1' });
    p.send({ t: 'gone', sessionId: 'p1/a2' });
    p.send({ t: 'gone', sessionId: 'p1' });
    expect(goneIds(v.conn.take())).toEqual(['p1/a1', 'p1/a2', 'p1']);
    // A child's own gone leaves the parent alone.
    const w = withChild();
    w.v.conn.take();
    w.p.send({ t: 'gone', sessionId: 'p1/a1' });
    expect(goneIds(w.v.conn.take())).toEqual(['p1/a1']);
    const snap = connectViewer(w.relay).conn.last();
    if (snap.t !== 'snapshot') throw new Error();
    expect(snap.producers[0].sessions.map((x) => x.id).sort()).toEqual(['other', 'p1', 'p1/a2']);
  });

  it('refuses commands for a subagent session without forwarding them', () => {
    const { p, v } = withChild();
    v.conn.take();
    p.conn.take();
    v.send({ t: 'cmd', id: 'c1', producerId: 'dev1:env1', sessionId: 'p1/a1', action: 'interrupt' });
    v.send({ t: 'cmd', id: 'c2', producerId: 'dev1:env1', sessionId: 'p1/a1', action: 'permission', key: 'k', option: 1 });
    v.send({ t: 'cmd', id: 'c3', producerId: 'dev1:env1', sessionId: 'p1/a1', action: 'answer', key: 'k', answers: [{ picks: [1] }] });
    expect(v.conn.take()).toEqual(
      ['c1', 'c2', 'c3'].map((id) => ({ t: 'cmdResult', id, ok: false, error: 'a subagent session is read only' })),
    );
    expect(p.conn.take()).toEqual([]);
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

  it('marks a producer offline on close, keeps its state, and drops it after 24 h', () => {
    const { relay, advance } = setup();
    const p = connectProducer(relay);
    p.send({ t: 'session', session: session('s1') });
    p.send({ t: 'items', sessionId: 's1', reset: true, items: [item(1)] });
    const v = connectViewer(relay);
    v.conn.take();
    p.link.onClose();
    expect(v.conn.take()).toEqual([{ t: 'offline', producerId: 'dev1:env1' }]);

    const late = connectViewer(relay);
    const snap = late.conn.last();
    if (snap.t !== 'snapshot') throw new Error();
    expect(snap.producers[0]).toMatchObject({ online: false });
    expect(snap.producers[0].sessions).toHaveLength(1);
    late.send({ t: 'open', producerId: 'dev1:env1', sessionId: 's1' });
    expect(late.conn.last()).toMatchObject({ t: 'backlog', items: [item(1)] });

    advance(24 * 3600 * 1000 - 1);
    relay.sweep();
    expect(v.conn.take()).toEqual([]);
    advance(1);
    relay.sweep();
    expect(v.conn.take()).toEqual([{ t: 'removed', producerId: 'dev1:env1' }]);
    const v3 = connectViewer(relay);
    expect(v3.conn.last()).toEqual({ t: 'snapshot', producers: [] });
  });

  it('a reconnecting producer starts afresh', () => {
    const { relay } = setup();
    const p = connectProducer(relay);
    p.send({ t: 'session', session: session('s1') });
    p.link.onClose();
    const p2 = connectProducer(relay);
    p2.send({ t: 'session', session: session('s2') });
    const v = connectViewer(relay);
    const snap = v.conn.last();
    if (snap.t !== 'snapshot') throw new Error();
    expect(snap.producers[0].online).toBe(true);
    expect(snap.producers[0].sessions.map((s) => s.id)).toEqual(['s2']);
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
    p1.link.onClose(); // the transport's close event arrives later
    expect(v.conn.take()).toEqual([]);
    p2.send({ t: 'session', session: session('s1') });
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

  it('refuses for an offline producer, an unknown producer or session, and an empty prompt', () => {
    const { p, v } = ready();
    v.send(prompt('a', { producerId: 'x:y' }));
    v.send(prompt('b', { sessionId: 'nope' }));
    v.send(prompt('c', { text: '   ' }));
    p.link.onClose();
    v.send(prompt('d'));
    const res = v.conn.take().filter((m) => m.t === 'cmdResult');
    expect(res.map((m) => m.t === 'cmdResult' && [m.id, m.ok])).toEqual([
      ['a', false],
      ['b', false],
      ['c', false],
      ['d', false],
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
    a.send({ t: 'session', session: session('sa') });
    b.send({ t: 'session', session: session('sb') });
    const va = connectViewer(relay, 'user_a');
    const vb = connectViewer(relay, 'user_b');
    const sa = va.conn.take()[0];
    const sb = vb.conn.take()[0];
    if (sa.t !== 'snapshot' || sb.t !== 'snapshot') throw new Error();
    expect(sa.producers[0].sessions.map((s) => s.id)).toEqual(['sa']);
    expect(sb.producers[0].sessions.map((s) => s.id)).toEqual(['sb']);

    a.send({ t: 'items', sessionId: 'sa', items: [item(1)] });
    expect(vb.conn.take()).toEqual([]);
    expect(va.conn.take()).toHaveLength(1);

    // Viewer B cannot reach A's session or producer.
    a.conn.take();
    b.conn.take();
    vb.send({ t: 'cmd', id: 'x', producerId: 'dev1:env1', sessionId: 'sa', action: 'interrupt' });
    expect(a.conn.take()).toEqual([]);
    expect(b.conn.take()).toEqual([]);
    expect(vb.conn.last()).toMatchObject({ t: 'cmdResult', id: 'x', ok: false });
    vb.send({ t: 'open', producerId: 'dev1:env1', sessionId: 'sa' });
    expect(vb.conn.last()).toEqual({ t: 'backlog', producerId: 'dev1:env1', sessionId: 'sa', items: [] });

    vb.conn.take();
    va.conn.take();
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
      expect(snap.producers[0].sessions).toHaveLength(1);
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

  it('forwards close for a pane of the tree only', () => {
    const { p, v } = ready();
    p.send({ t: 'tree', workspaces: [{ id: 'ws1', name: 'W', panes: [{ id: 'pane1', title: 'claude', sessionIds: ['s1'] }] }] });
    v.conn.take();
    p.conn.take();
    v.send({ t: 'cmd', id: 'c1', producerId: 'dev1:env1', sessionId: 's1', action: 'close', paneId: 'pane1' });
    expect(p.conn.take()).toEqual([{ t: 'cmd', id: 'r1', sessionId: '', action: 'close', paneId: 'pane1' }]);
    v.send({ t: 'cmd', id: 'c2', producerId: 'dev1:env1', sessionId: '', action: 'close', paneId: 'other' });
    v.send({ t: 'cmd', id: 'c3', producerId: 'dev1:env1', sessionId: '', action: 'close' });
    expect(v.conn.take()).toEqual([
      { t: 'cmdResult', id: 'c2', ok: false, error: 'unknown_pane' },
      { t: 'cmdResult', id: 'c3', ok: false, error: 'unknown_pane' },
    ]);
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

  it('refuses unknown launchers and workspaces without forwarding', () => {
    const { p, v } = ready();
    v.conn.take();
    v.send(spawn('a', { launcher: 'bash' }));
    v.send(spawn('b', { launcher: undefined }));
    v.send(spawn('c', { workspaceId: 'nope' }));
    v.send(spawn('d', { workspaceId: undefined }));
    v.send(spawn('e', { launcher: 'CCC' }));
    expect(v.conn.take()).toEqual([
      { t: 'cmdResult', id: 'a', ok: false, error: 'unknown_launcher' },
      { t: 'cmdResult', id: 'b', ok: false, error: 'unknown_launcher' },
      { t: 'cmdResult', id: 'c', ok: false, error: 'unknown_workspace' },
      { t: 'cmdResult', id: 'd', ok: false, error: 'unknown_workspace' },
      { t: 'cmdResult', id: 'e', ok: false, error: 'unknown_launcher' },
    ]);
    expect(p.conn.take()).toEqual([]);
    // A workspace that appears in a later tree is accepted.
    p.send({ t: 'tree', workspaces: [{ id: 'ws2', name: 'W2', panes: [] }] });
    v.send(spawn('f', { workspaceId: 'ws2' }));
    v.send(spawn('g'));
    expect(p.conn.take()).toHaveLength(1);
    expect(v.conn.last()).toEqual({ t: 'cmdResult', id: 'g', ok: false, error: 'unknown_workspace' });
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
    p.send({ t: 'session', session: session('p1') });
    p.send({ t: 'session', session: session('p1/a1', { parentId: 'p1', taskId: 't1' }) });
    p.send({ t: 'session', session: session('s2') });
    const v = connectViewer(relay);
    v.conn.take();
    return { relay, p, v };
  }
  const snapOf = (relay: Relay) => {
    const snap = connectViewer(relay).conn.last();
    if (snap.t !== 'snapshot') throw new Error('snapshot first');
    return snap.producers[0];
  };

  it('forwards the latest list per session and includes it in the snapshot', () => {
    const { relay, p, v } = ready();
    expect(snapOf(relay).commands).toBeUndefined();
    p.send({ t: 'commands', sessionId: 'p1', commands: cmds });
    p.send({ t: 'commands', sessionId: 's2', commands: [] });
    expect(v.conn.take()).toEqual([
      { t: 'fwd', producerId: 'dev1:env1', msg: { t: 'commands', sessionId: 'p1', commands: cmds } },
      { t: 'fwd', producerId: 'dev1:env1', msg: { t: 'commands', sessionId: 's2', commands: [] } },
    ]);
    expect(snapOf(relay).commands).toEqual({ p1: cmds, s2: [] });
    p.send({ t: 'commands', sessionId: 'p1', commands: [cmds[1]] });
    expect(snapOf(relay).commands?.p1).toEqual([cmds[1]]);
  });

  it('drops commands for unknown sessions and invalid lists', () => {
    const { relay, p, v } = ready();
    p.send({ t: 'commands', sessionId: 'nope', commands: cmds });
    p.send({ t: 'commands', sessionId: 'p1', commands: Array.from({ length: 301 }, (_, i) => ({ name: `c${i}`, source: 'user' })) });
    p.send({ t: 'commands', sessionId: 'p1', commands: [{ name: '', source: 'user' }] });
    p.send({ t: 'commands', sessionId: 'p1', commands: [{ name: 'x' }] });
    p.send({ t: 'commands', sessionId: 'p1', commands: [{ name: 'x', source: 'user', description: 'd'.repeat(1025) }] });
    expect(v.conn.take()).toEqual([]);
    expect(p.conn.closed).toBeNull();
    expect(snapOf(relay).commands).toBeUndefined();
    p.send({ t: 'commands', sessionId: 'p1', commands: Array.from({ length: 300 }, (_, i) => ({ name: `c${i}`, source: 'user' })) });
    expect(snapOf(relay).commands?.p1).toHaveLength(300);
  });

  it('drops them with the session, its subagents and a new hello', () => {
    const { relay, p } = ready();
    p.send({ t: 'commands', sessionId: 'p1', commands: cmds });
    p.send({ t: 'commands', sessionId: 'p1/a1', commands: cmds });
    p.send({ t: 'commands', sessionId: 's2', commands: cmds });
    p.send({ t: 'gone', sessionId: 'p1' });
    expect(Object.keys(snapOf(relay).commands ?? {})).toEqual(['s2']);
    // The session coming back does not bring the old list back.
    p.send({ t: 'session', session: session('p1') });
    expect(Object.keys(snapOf(relay).commands ?? {})).toEqual(['s2']);
    // A new socket's hello starts afresh.
    const p2 = connectProducer(relay);
    p2.send({ t: 'session', session: session('s2') });
    expect(snapOf(relay).commands).toBeUndefined();
  });

  const resumable = [
    { id: 'old-1', title: 'Fix the login redirect', updatedAt: 1_700_000_000_000, prompts: 4 },
    { id: 'old-2', title: '', updatedAt: 1_699_000_000_000 },
  ];

  it('keeps the resumable list with the commands, in fwd and in the snapshot', () => {
    const { relay, p, v } = ready();
    p.send({ t: 'commands', sessionId: 'p1', commands: cmds, resumable });
    p.send({ t: 'commands', sessionId: 's2', commands: cmds });
    expect(v.conn.take()).toEqual([
      { t: 'fwd', producerId: 'dev1:env1', msg: { t: 'commands', sessionId: 'p1', commands: cmds, resumable } },
      { t: 'fwd', producerId: 'dev1:env1', msg: { t: 'commands', sessionId: 's2', commands: cmds } },
    ]);
    expect(snapOf(relay).resumable).toEqual({ p1: resumable });
    // The whole list each time: a frame without one clears it.
    p.send({ t: 'commands', sessionId: 'p1', commands: cmds, resumable: [resumable[1]] });
    expect(snapOf(relay).resumable).toEqual({ p1: [resumable[1]] });
    p.send({ t: 'commands', sessionId: 'p1', commands: cmds });
    expect(snapOf(relay).resumable).toBeUndefined();
    expect(snapOf(relay).commands?.p1).toEqual(cmds);
  });

  it('drops a malformed resumable list but keeps the commands', () => {
    const { relay, p, v } = ready();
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
      expect(snapOf(relay).commands?.p1).toEqual(cmds);
      expect(snapOf(relay).resumable).toBeUndefined();
    }
    expect(p.conn.closed).toBeNull();
    const max = Array.from({ length: 50 }, (_, i) => ({ id: `r${i}`.padEnd(512, 'x'), title: 't'.repeat(1024), updatedAt: i, prompts: 0 }));
    p.send({ t: 'commands', sessionId: 'p1', commands: cmds, resumable: max });
    expect(snapOf(relay).resumable?.p1).toHaveLength(50);
  });

  it('drops the resumable list with the session and a new hello', () => {
    const { relay, p } = ready();
    p.send({ t: 'commands', sessionId: 'p1', commands: cmds, resumable });
    p.send({ t: 'commands', sessionId: 's2', commands: cmds, resumable });
    p.send({ t: 'gone', sessionId: 'p1' });
    expect(Object.keys(snapOf(relay).resumable ?? {})).toEqual(['s2']);
    const p2 = connectProducer(relay);
    p2.send({ t: 'session', session: session('s2') });
    expect(snapOf(relay).resumable).toBeUndefined();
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
    const { p, v, relay } = ready();
    const snap = connectViewer(relay).conn.last();
    if (snap.t !== 'snapshot') throw new Error('snapshot first');
    expect(snap.producers[0].workspaces.map((w) => w.active)).toEqual([true, undefined]);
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

  it('refuses workspace ids that are not in the tree, and missing name or folder, without forwarding', () => {
    const { p, v } = ready(true, { rateLimit: { count: 100, windowMs: 10_000 } });
    for (const action of ['wsRename', 'wsFolder', 'wsClose', 'wsActivate']) {
      v.send(cmd(`${action}-x`, action, { workspaceId: 'nope', name: 'N', cwd: '/d' }));
      v.send(cmd(`${action}-y`, action, { name: 'N', cwd: '/d' }));
    }
    v.send(cmd('n1', 'wsRename', { workspaceId: 'ws1' }));
    v.send(cmd('n2', 'wsRename', { workspaceId: 'ws1', name: '   ' }));
    v.send(cmd('f1', 'wsFolder', { workspaceId: 'ws1' }));
    v.send(cmd('f2', 'wsFolder', { workspaceId: 'ws1', cwd: '' }));
    const errs = v.conn.take().map((m) => (m.t === 'cmdResult' ? [m.id, m.error] : null));
    expect(errs).toEqual([
      ...['wsRename', 'wsFolder', 'wsClose', 'wsActivate'].flatMap((a) => [
        [`${a}-x`, 'unknown_workspace'],
        [`${a}-y`, 'unknown_workspace'],
      ]),
      ['n1', 'bad_name'],
      ['n2', 'bad_name'],
      ['f1', 'bad_folder'],
      ['f2', 'bad_folder'],
    ]);
    expect(p.conn.take()).toEqual([]);
    // A workspace that appears in a later tree is accepted; one that left is refused.
    p.send({ t: 'tree', workspaces: [{ id: 'ws3', name: 'W3', panes: [] }] });
    v.send(cmd('k', 'wsActivate', { workspaceId: 'ws3' }));
    v.send(cmd('l', 'wsActivate', { workspaceId: 'ws1' }));
    expect(p.conn.take()).toHaveLength(1);
    expect(v.conn.last()).toEqual({ t: 'cmdResult', id: 'l', ok: false, error: 'unknown_workspace' });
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
    expect(v.conn.take()).toEqual([{ t: 'cmdResult', id: 'c', ok: false, error: 'unknown window' }]);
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

  it('only from a window that allows it, for a file an item lists', () => {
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
    const cases: [Partial<typeof req>, number][] = [[{ path: '/etc/passwd' }, 404], [{ sessionId: 'nope' }, 404], [{ producerId: 'x:y' }, 404]];
    for (const [over, status] of cases) {
      const s = new Sink();
      relay.pullFile('user_a', { ...req, ...over }, s);
      expect(s.failed?.[0]).toBe(status);
    }
    const other = new Sink();
    relay.pullFile('user_b', req, other);
    expect(other.failed?.[0]).toBe(404);
    expect(p.conn.take()).toEqual([]);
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
  const perm = (key: string) => ({ kind: 'permission' as const, key, tool: 'Bash', summary: 'rm -rf build' });

  function alerting(opts: ConstructorParameters<typeof Relay>[0] = {}) {
    const alerts: { user: string; kind: string; session: string; window: string }[] = [];
    const s = setup({ onAlert: (user, a) => alerts.push({ user, kind: a.alert.kind, session: a.session.id, window: a.windowName }), ...opts });
    return { ...s, alerts };
  }

  it('alerts when a known session starts waiting or finishes, not when it first appears', () => {
    const { relay, alerts } = alerting();
    const p = connectProducer(relay);
    p.send({ t: 'session', session: session('s1', { state: 'waiting', pending: perm('k1') }) });
    expect(alerts).toEqual([]);
    p.send({ t: 'session', session: session('s1', { state: 'working' }) });
    p.send({ t: 'session', session: session('s1', { state: 'waiting', pending: perm('k2') }) });
    p.send({ t: 'session', session: session('s1', { state: 'waiting', pending: perm('k2') }) });
    p.send({ t: 'session', session: session('s1', { state: 'working' }) });
    p.send({ t: 'session', session: session('s1', { state: 'done' }) });
    expect(alerts).toEqual([
      { user: 'user_a', kind: 'permission', session: 's1', window: 'Main' },
      { user: 'user_a', kind: 'finished', session: 's1', window: 'Main' },
    ]);
  });

  it('a window that reconnects re-announces its sessions without alerting', () => {
    const { relay, alerts } = alerting();
    const p = connectProducer(relay);
    p.send({ t: 'session', session: session('s1', { state: 'working' }) });
    const again = connectProducer(relay);
    again.send({ t: 'session', session: session('s1', { state: 'done' }) });
    expect(alerts).toEqual([]);
  });

  it('no alert while the user is looking at the session on the Mac (watched)', () => {
    const { relay, alerts } = alerting();
    const p = connectProducer(relay);
    p.send({ t: 'session', session: session('s1', { state: 'working', watched: true }) });
    p.send({ t: 'session', session: session('s1', { state: 'done', watched: true }) });
    p.send({ t: 'session', session: session('s1', { state: 'waiting', pending: perm('k1'), watched: true }) });
    expect(alerts).toEqual([]);
    p.send({ t: 'session', session: session('s1', { state: 'working' }) });
    p.send({ t: 'session', session: session('s1', { state: 'done' }) });
    expect(alerts.map((a) => a.kind)).toEqual(['finished']);
  });

  it('subagent sessions never alert', () => {
    const { relay, alerts } = alerting();
    const p = connectProducer(relay);
    p.send({ t: 'session', session: session('sub', { parentId: 's1' }) });
    p.send({ t: 'session', session: session('sub', { parentId: 's1', state: 'done' }) });
    expect(alerts).toEqual([]);
  });

  it('waits while an app says it is in front, until it says otherwise or stops repeating it', () => {
    const { relay, alerts, advance } = alerting({ focusTtlMs: 60_000 });
    const p = connectProducer(relay);
    const v = connectViewer(relay);
    const flip = () => {
      p.send({ t: 'session', session: session('s1', { state: 'working' }) });
      p.send({ t: 'session', session: session('s1', { state: 'done' }) });
    };
    p.send({ t: 'session', session: session('s1') });
    v.send({ t: 'focus', active: true });
    flip();
    expect(alerts).toHaveLength(0);
    v.send({ t: 'focus', active: false });
    flip();
    expect(alerts).toHaveLength(1);
    v.send({ t: 'focus', active: true });
    advance(60_000);
    flip();
    expect(alerts).toHaveLength(2);
    // Another user's app in front changes nothing here.
    connectViewer(relay, 'user_b').send({ t: 'focus', active: true });
    flip();
    expect(alerts).toHaveLength(3);
  });

  it('the context, read later, has the workspace and the last reply, or nothing once the person answered', () => {
    const events: AlertEvent[] = [];
    const { relay } = setup({ onAlert: (_u, a) => events.push(a) });
    const p = connectProducer(relay);
    p.send({ t: 'tree', workspaces: [{ id: 'ws1', name: 'splitgrid-rs', panes: [] }] });
    p.send({ t: 'session', session: session('s1') });
    p.send({ t: 'session', session: session('s1', { state: 'done' }) });
    p.send({ t: 'items', sessionId: 's1', reset: true, items: [item(1), item(2, { kind: 'user', text: 'thanks' }), item(3, { text: 'All green.' })] });
    expect(events[0].context()).toMatchObject({ windowName: 'Main', workspaceName: 'splitgrid-rs', lastText: 'All green.' });
    p.send({ t: 'session', session: session('s1', { state: 'waiting', pending: perm('k1') }) });
    p.send({ t: 'session', session: session('s1', { state: 'working' }) });
    expect(events[1].context()).toBeNull();
    expect(events[0].context()).toBeNull();
  });

  it('a viewer that closes no longer holds pushes back', () => {
    const { relay, alerts } = alerting();
    const p = connectProducer(relay);
    const v = connectViewer(relay);
    p.send({ t: 'session', session: session('s1') });
    v.send({ t: 'focus', active: true });
    v.link.onClose();
    p.send({ t: 'session', session: session('s1', { state: 'done' }) });
    expect(alerts).toHaveLength(1);
  });
});
