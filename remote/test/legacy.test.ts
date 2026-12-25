// A v1 window (Lite 0.1.0) on the v2 relay: the relay keeps a bounded copy of what it streams while it is online and
// answers `sync` and `open` for it (PROTOCOL.md, "v1 producers (compatibility)").
import { describe, expect, it } from 'vitest';
import { LegacyPool, LegacyStore, legacyAlert, plainText, sessionAlert } from '../lib/legacy';
import type { Item, Session, ToViewer } from '../lib/protocol';
import { CLOSE, Relay, type AlertEvent, type Conn, type FileSink, type UploadSink } from '../lib/relay';

class FakeConn implements Conn {
  sent: unknown[] = [];
  /** What `buffered()` says: bytes still to be written out. */
  pending = 0;
  buffered() {
    return this.pending;
  }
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
}

/** Timers the test fires by hand. */
function timers() {
  const due: { at: number; fn: () => void }[] = [];
  return {
    schedule: (fn: () => void, ms: number) => void due.push({ at: ms, fn }),
    fire: () => due.splice(0).forEach((d) => d.fn()),
    get count() {
      return due.length;
    },
  };
}

function setup(opts: ConstructorParameters<typeof Relay>[0] = {}) {
  let t = 1_000_000;
  let n = 0;
  const clock = timers();
  const events: (AlertEvent & { user: string })[] = [];
  const relay = new Relay({ now: () => t, newId: () => `r${++n}`, schedule: clock.schedule, onAlert: (user, a) => events.push({ user, ...a }), ...opts });
  return { relay, clock, events, advance: (ms: number) => (t += ms) };
}

const hello = (v: number, deviceId = 'dev1', envId = 'env1', over: Record<string, unknown> = {}) => ({
  t: 'hello',
  v,
  producerId: `${deviceId}:${envId}`,
  deviceId,
  deviceName: 'Test Mac',
  envId,
  envName: 'Main',
  control: true,
  ...over,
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
const tree = { t: 'tree', workspaces: [{ id: 'ws1', name: 'Proj', panes: [{ id: 'pane1', title: 'claude', sessionIds: ['s1'] }] }] };

function producer(relay: Relay, v = 1, user = 'user_a', deviceId = 'dev1', envId = 'env1', over: Record<string, unknown> = {}) {
  const conn = new FakeConn();
  const link = relay.connectProducer(user, conn);
  const send = (m: unknown) => link.onMessage(JSON.stringify(m));
  send(hello(v, deviceId, envId, over));
  return { conn, link, send, pid: `${deviceId}:${envId}` };
}

function viewer(relay: Relay, user = 'user_a') {
  const conn = new FakeConn();
  const link = relay.connectViewer(user, conn);
  return { conn, link, send: (m: unknown) => link.onMessage(JSON.stringify(m)) };
}

/** A v1 window that streamed a tree, a parent and its subagent (sent first), items and commands, its burst over. */
function streamed(opts: ConstructorParameters<typeof Relay>[0] = {}) {
  const env = setup(opts);
  const p = producer(env.relay);
  p.send(tree);
  p.send({ t: 'session', session: session('s1/a1', { parentId: 's1', taskId: 't1' }) });
  p.send({ t: 'session', session: session('s1') });
  p.send({ t: 'items', sessionId: 's1', items: [item(1), item(2, { files: [{ path: '/w/a.png', name: 'a.png', size: 3, kind: 'image' }] })] });
  p.send({ t: 'commands', sessionId: 's1', commands: [{ name: 'compact', source: 'builtin' }], resumable: [{ id: 'old', title: 'Earlier', updatedAt: 1 }] });
  env.advance(2_000);
  env.relay.sweep();
  return { ...env, p };
}

describe('v1 windows', () => {
  it('accepts a v1 hello and never sends it v2 frames', () => {
    const { relay } = setup();
    const v = viewer(relay);
    v.conn.take();
    const p = producer(relay);
    expect(p.conn.closed).toBeNull();
    expect(v.conn.take()).toEqual([{ t: 'fwd', producerId: 'dev1:env1', msg: hello(1) }]);
    viewer(relay);
    v.link.onClose();
    // No viewers, sync or open: a v1 window knows none of them.
    v.send({ t: 'open', producerId: 'dev1:env1', sessionId: 's1' });
    expect(p.conn.take()).toEqual([]);
    expect(relay.stats()).toMatchObject({ online: 1, legacy: 1 });
  });

  it('replays its copy to a viewer that connects: tree, sessions parents first, commands, synced', () => {
    const { relay } = streamed();
    const v = viewer(relay);
    const [snap, ...rest] = v.conn.take<{ t: string; msg?: { t: string; session?: Session } }>();
    expect(snap).toMatchObject({ t: 'snapshot', producers: [{ producerId: 'dev1:env1', v: 1, online: true, workspaces: [], sessions: [] }] });
    expect(rest.map((m) => m.msg?.t)).toEqual(['tree', 'session', 'session', 'commands', 'synced']);
    expect(rest.filter((m) => m.msg?.t === 'session').map((m) => m.msg?.session?.id)).toEqual(['s1', 's1/a1']);
    expect(rest[3]).toEqual({
      t: 'fwd',
      producerId: 'dev1:env1',
      msg: { t: 'commands', sessionId: 's1', commands: [{ name: 'compact', source: 'builtin' }], resumable: [{ id: 'old', title: 'Earlier', updatedAt: 1 }] },
    });
  });

  it('ends its first burst with a synced to every viewer once it goes quiet, or 15 s after its hello at the latest', () => {
    const { relay, advance } = setup();
    const early = viewer(relay);
    const p = producer(relay);
    p.send(tree);
    // A viewer that joins during the burst gets what there is, without synced: the burst's own one follows.
    const mid = viewer(relay);
    expect(mid.conn.take<{ msg?: { t: string } }>().map((m) => m.msg?.t)).toEqual([undefined, 'tree']);
    early.conn.take();
    advance(1_000);
    relay.sweep();
    expect(early.conn.take()).toEqual([]);
    // State keeps coming: the end moves on, up to 15 s after the hello.
    for (let i = 0; i < 20; i++) {
      advance(1_000);
      p.send({ t: 'session', session: session(`s${i}`) });
      relay.sweep();
    }
    const synced = (c: FakeConn) => c.take<{ msg?: { t: string } }>().filter((m) => m.msg?.t === 'synced').length;
    expect(synced(early.conn)).toBe(1);
    expect(synced(mid.conn)).toBe(1);
    // Later viewers get their own synced at the end of the replay.
    expect(synced(viewer(relay).conn)).toBe(1);
  });

  it('answers an open from its copy, only to that viewer; an unknown session gets an empty backlog', () => {
    const { relay, p } = streamed({ backlogFrameBytes: 60 });
    const a = viewer(relay);
    const b = viewer(relay);
    a.conn.take();
    b.conn.take();
    p.conn.take();
    a.send({ t: 'open', producerId: 'dev1:env1', sessionId: 's1' });
    const frames = a.conn.take<{ t: string; items: Item[]; append?: boolean }>();
    expect(frames.map((f) => [f.t, f.items.map((i) => i.id), f.append ?? false])).toEqual([
      ['backlog', ['i1'], false],
      ['backlog', ['i2'], true],
    ]);
    a.send({ t: 'open', producerId: 'dev1:env1', sessionId: 'nope' });
    expect(a.conn.take()).toEqual([{ t: 'backlog', producerId: 'dev1:env1', sessionId: 'nope', items: [] }]);
    expect(b.conn.take()).toEqual([]);
    expect(p.conn.take()).toEqual([]);
  });

  it('keeps live deltas in the copy and forwards them; drops items and commands of an unannounced session', () => {
    const { relay, p } = streamed();
    const v = viewer(relay);
    v.conn.take();
    p.send({ t: 'items', sessionId: 's1', items: [item(3)] });
    p.send({ t: 'items', sessionId: 'ghost', items: [item(1)] });
    p.send({ t: 'commands', sessionId: 'ghost', commands: [] });
    expect(v.conn.take<{ msg: { t: string } }>().map((m) => m.msg.t)).toEqual(['items']);
    v.send({ t: 'open', producerId: 'dev1:env1', sessionId: 's1' });
    expect(v.conn.take<{ items: Item[] }>()[0].items.map((i) => i.id)).toEqual(['i1', 'i2', 'i3']);
    // A reset replaces; gone takes the subagents along (a gone each to viewers).
    p.send({ t: 'items', sessionId: 's1', reset: true, items: [item(9)] });
    p.send({ t: 'gone', sessionId: 's1' });
    expect(v.conn.take<{ msg: { t: string; sessionId?: string } }>().map((m) => [m.msg.t, m.msg.sessionId])).toEqual([
      ['items', 's1'],
      ['gone', 's1/a1'],
      ['gone', 's1'],
    ]);
    const late = viewer(relay);
    expect(late.conn.take<{ msg?: { t: string } }>().map((m) => m.msg?.t)).toEqual([undefined, 'tree', 'synced']);
  });

  it('forgets the copy when the window goes; a new socket starts empty', () => {
    const { relay, advance } = streamed();
    expect(relay.stats().legacy).toBe(1);
    // Another user's window coming and going leaves this one's copy alone.
    producer(relay, 1, 'user_b').link.onClose();
    expect(relay.stats()).toMatchObject({ legacy: 1 });
    const again = producer(relay);
    advance(20_000);
    relay.sweep();
    const v = viewer(relay);
    expect(v.conn.take<{ msg?: { t: string; workspaces?: unknown[] } }>().map((m) => [m.msg?.t, m.msg?.workspaces?.length])).toEqual([
      [undefined, undefined],
      ['tree', 0],
      ['synced', undefined],
    ]);
    again.link.onClose();
    expect(relay.stats()).toMatchObject({ online: 0, legacy: 0 });
  });

  it('does on its behalf the checks a v2 window does itself', () => {
    const { relay, p } = streamed();
    const v = viewer(relay);
    v.conn.take();
    p.conn.take();
    const cmd = (over: Record<string, unknown>) => {
      v.send({ t: 'cmd', id: 'c', producerId: 'dev1:env1', sessionId: 's1', action: 'prompt', text: 'hi', ...over });
      return (v.conn.take<{ error?: string }>()[0] ?? {}).error;
    };
    expect(cmd({ sessionId: 'nope' })).toBe('unknown session');
    expect(cmd({ sessionId: 's1/a1' })).toBe('a subagent session is read only');
    expect(cmd({ action: 'spawn', sessionId: '', launcher: 'claude', workspaceId: 'ws1' })).toBe('unknown_launcher');
    expect(cmd({ action: 'close', sessionId: '', paneId: 'other' })).toBe('unknown_pane');
    expect(cmd({ action: 'wsRename', sessionId: '', workspaceId: 'other', name: 'x' })).toBe('unknown_workspace');
    expect(p.conn.take()).toEqual([]);
    // What passes goes on.
    expect(cmd({})).toBeUndefined();
    expect(cmd({ action: 'close', sessionId: '', paneId: 'pane1' })).toBeUndefined();
    expect(cmd({ action: 'wsRename', sessionId: '', workspaceId: 'ws1', name: 'x' })).toBeUndefined();
    expect(p.conn.take<{ action: string }>().map((m) => m.action)).toEqual(['prompt', 'close', 'wsRename']);
  });

  it('spawn only into a workspace of its tree', () => {
    const { relay } = setup();
    const w = producer(relay, 1, 'user_a', 'dev1', 'env1', { launchers: [{ cmd: 'claude', label: 'Claude Code' }] });
    w.send(tree);
    const v = viewer(relay);
    v.conn.take();
    v.send({ t: 'cmd', id: 'c1', producerId: 'dev1:env1', sessionId: '', action: 'spawn', launcher: 'claude', workspaceId: 'other' });
    expect(v.conn.take()).toEqual([{ t: 'cmdResult', id: 'c1', ok: false, error: 'unknown_workspace' }]);
    v.send({ t: 'cmd', id: 'c2', producerId: 'dev1:env1', sessionId: '', action: 'spawn', launcher: 'claude', workspaceId: 'ws1' });
    expect(w.conn.take()).toEqual([{ t: 'cmd', id: 'r2', sessionId: '', action: 'spawn', workspaceId: 'ws1', launcher: 'claude' }]);
  });

  it('serves only listed files of main sessions, and uploads only to main sessions', () => {
    const env = setup();
    const p = producer(env.relay, 1, 'user_a', 'dev1', 'env1', { files: true, uploads: true });
    p.send(tree);
    p.send({ t: 'session', session: session('s1') });
    p.send({ t: 'session', session: session('s1/a1', { parentId: 's1' }) });
    p.send({ t: 'items', sessionId: 's1', items: [item(1, { files: [{ path: '/w/a.png', name: 'a.png', size: 3, kind: 'image' }] })] });
    p.conn.take();
    const failed: [number, string][] = [];
    const sink = (): FileSink => ({ start() {}, write: () => Promise.resolve(), end() {}, fail: (s, e) => void failed.push([s, e]) });
    const req = { producerId: 'dev1:env1', sessionId: 's1', path: '/w/a.png' };
    env.relay.pullFile('user_a', { ...req, path: '/etc/passwd' }, sink());
    env.relay.pullFile('user_a', { ...req, sessionId: 's1/a1' }, sink());
    env.relay.pullFile('user_a', { ...req, sessionId: 'nope' }, sink());
    expect(failed).toEqual([
      [404, 'unknown_file'],
      [404, 'unknown session'],
      [404, 'unknown session'],
    ]);
    expect(p.conn.take()).toEqual([]);
    env.relay.pullFile('user_a', req, sink());
    expect(p.conn.take()).toEqual([{ t: 'cmd', id: 'r1', sessionId: 's1', action: 'file', path: '/w/a.png', offset: 0 }]);

    const upFailed: [number, string][] = [];
    const upSink: UploadSink = { done() {}, fail: (s, e) => void upFailed.push([s, e]) };
    const body = { next: () => Promise.resolve(Buffer.alloc(0)) };
    env.relay.pushUpload('user_a', { producerId: 'dev1:env1', sessionId: 's1/a1', ext: 'png', size: 0 }, body, upSink);
    env.relay.pushUpload('user_a', { producerId: 'dev1:env1', sessionId: 'nope', ext: 'png', size: 0 }, body, upSink);
    expect(upFailed).toEqual([
      [404, 'unknown_session'],
      [404, 'unknown_session'],
    ]);
  });

  it('pushes the old way: a change worth it, if still so a moment later', () => {
    const { relay, p, clock, events } = streamed();
    // First seen, subagent or watched: never.
    p.send({ t: 'session', session: session('s2', { state: 'done' }) });
    p.send({ t: 'session', session: session('s1/a1', { parentId: 's1', state: 'done' }) });
    p.send({ t: 'session', session: session('s1', { state: 'done', watched: true }) });
    expect(clock.count).toBe(0);
    p.send({ t: 'session', session: session('s1', { state: 'working' }) });
    p.send({ t: 'items', sessionId: 's1', items: [item(5, { text: '**All** green.' })] });
    p.send({ t: 'session', session: session('s1', { state: 'done', title: 'Fix the tests' }) });
    expect(clock.count).toBe(1);
    clock.fire();
    expect(events).toEqual([
      {
        user: 'user_a',
        producerId: 'dev1:env1',
        windowName: 'Main',
        alert: { t: 'alert', sessionId: 's1', workspaceId: 'ws1', kind: 'finished', title: 'Claude Code · Finished', subtitle: 'Main › Proj', body: 'Fix the tests\nAll green.' },
      },
    ]);
    // A permission answered before the moment passes: no push.
    const perm = { kind: 'permission' as const, key: 'k1', tool: 'Bash', summary: 'rm -rf build' };
    p.send({ t: 'session', session: session('s1', { state: 'working' }) });
    p.send({ t: 'session', session: session('s1', { state: 'waiting', pending: perm }) });
    p.send({ t: 'session', session: session('s1', { state: 'working' }) });
    clock.fire();
    expect(events).toHaveLength(1);
    // Asked again and left waiting: pushed, urgent kind.
    p.send({ t: 'session', session: session('s1', { state: 'waiting', pending: perm }) });
    clock.fire();
    expect(events[1].alert).toMatchObject({ kind: 'permission', body: 'Bash: rm -rf build' });
    // The window gone before the moment passes: nothing.
    p.send({ t: 'session', session: session('s1', { state: 'working' }) });
    p.send({ t: 'session', session: session('s1', { state: 'done' }) });
    p.link.onClose();
    clock.fire();
    expect(events).toHaveLength(2);
  });

  it('holds pushes back while an app is in front, as for a v2 window', () => {
    const { relay, p, clock, events } = streamed();
    const v = viewer(relay);
    v.send({ t: 'focus', active: true });
    p.send({ t: 'session', session: session('s1', { state: 'done' }) });
    clock.fire();
    expect(events).toEqual([]);
  });

  it('leaves v2 windows as they are, in the same room', () => {
    const { relay } = streamed();
    const p2 = producer(relay, 2, 'user_a', 'dev2', 'env1');
    const v = viewer(relay);
    // The v2 window is asked to sync; the v1 one is replayed by the relay.
    expect(p2.conn.take()).toEqual([
      { t: 'viewers', count: 0 },
      { t: 'viewers', count: 1 },
      { t: 'sync' },
    ]);
    const frames = v.conn.take<{ producerId?: string; msg?: { t: string } }>();
    expect(frames.filter((f) => f.producerId === 'dev2:env1')).toEqual([]);
    expect(frames.filter((f) => f.producerId === 'dev1:env1').map((f) => f.msg?.t)).toEqual(['tree', 'session', 'session', 'commands', 'synced']);
    v.send({ t: 'open', producerId: 'dev2:env1', sessionId: 's1' });
    expect(p2.conn.take()).toEqual([{ t: 'open', id: 'r1', sessionId: 's1' }]);
    p2.send({ t: 'session', session: session('s9') });
    p2.send({ t: 'session', session: session('s9', { state: 'done' }) });
    expect(relay.stats()).toMatchObject({ online: 2, legacy: 1 });
  });
});

describe('the copy', () => {
  const limits = { items: 5, sessions: 3, bytes: 1_000 };

  it('keeps the last items of a session', () => {
    const st = new LegacyStore(limits);
    st.putSession(session('s1'));
    st.putItems('s1', Array.from({ length: 8 }, (_, i) => item(i + 1)), false);
    expect(st.items.get('s1')!.map((i) => i.seq)).toEqual([4, 5, 6, 7, 8]);
  });

  it('keeps 300 items per session by default', () => {
    const st = new LegacyStore();
    st.putSession(session('s1'));
    st.putItems('s1', Array.from({ length: 350 }, (_, i) => item(i + 1)), false);
    expect(st.items.get('s1')).toHaveLength(300);
  });

  it('drops ended sessions first past the cap, then the oldest, with their subagents', () => {
    const st = new LegacyStore(limits);
    st.putSession(session('a'));
    st.putSession(session('b', { state: 'ended' }));
    st.putSession(session('c'));
    st.putSession(session('d'));
    expect([...st.sessions.keys()]).toEqual(['a', 'c', 'd']);
    st.putSession(session('d/x', { parentId: 'd' }));
    expect([...st.sessions.keys()]).toEqual(['c', 'd', 'd/x']);
  });

  it('trims the oldest items of the largest sessions past the byte budget', () => {
    const st = new LegacyStore({ items: 300, sessions: 10, bytes: 1_000 });
    st.putSession(session('big'));
    st.putSession(session('small'));
    st.putItems('small', [item(1)], false);
    st.putItems('big', Array.from({ length: 10 }, (_, i) => item(i + 1, { text: 'x'.repeat(200) })), false);
    expect(st.heldBytes).toBeLessThanOrEqual(1_000);
    const big = st.items.get('big')!;
    expect(big.at(-1)!.seq).toBe(10);
    expect(big.length).toBeLessThan(10);
    expect(st.items.get('small')).toHaveLength(1);
    st.gone('big');
    st.gone('small');
    expect(st.heldBytes).toBe(0);
  });

  it('spreads trimming across sessions instead of wiping a newly arrived session to empty', () => {
    const st = new LegacyStore({ items: 300, sessions: 20, bytes: 10_000 });
    for (let s = 1; s <= 6; s++) {
      const id = `s${s}`;
      st.putSession(session(id));
      st.putItems(id, Array.from({ length: 10 }, (_, i) => item(i + 1, { text: 'x'.repeat(200) })), true);
    }
    expect(st.heldBytes).toBeLessThanOrEqual(10_000);
    for (let s = 1; s <= 6; s++) {
      const list = st.items.get(`s${s}`)!;
      expect(list.length).toBeGreaterThan(0);
      expect(list.at(-1)!.seq).toBe(10);
    }
  });
});

describe('alert rules and text', () => {
  it('only a change of a known main session', () => {
    expect(sessionAlert(undefined, session('s', { state: 'done' }))).toBeNull();
    expect(sessionAlert(session('s'), session('s', { state: 'done' }))).toEqual({ kind: 'finished' });
    expect(sessionAlert(session('s', { state: 'ready' }), session('s', { state: 'done' }))).toBeNull();
    expect(sessionAlert(session('s'), session('s', { state: 'waiting' }))).toEqual({ kind: 'waiting' });
    expect(sessionAlert(session('s', { state: 'waiting' }), session('s', { state: 'waiting' }))).toBeNull();
    expect(sessionAlert(session('s', { parentId: 'p' }), session('s', { state: 'done', parentId: 'p' }))).toBeNull();
    const q = { kind: 'question' as const, key: 'q1', questions: [{ question: 'Which?', options: [{ label: 'A' }, { label: 'B' }] }] };
    expect(sessionAlert(session('s', { state: 'waiting' }), session('s', { state: 'waiting', pending: q }))).toEqual({ kind: 'question', question: 'Which?' });
  });

  it('writes a question with its options and plain text of the reply', () => {
    const st = new LegacyStore();
    const q = { kind: 'question' as const, questions: [{ question: 'Which?', options: [{ label: 'A' }, { label: 'B' }] }] };
    const s = session('s', { state: 'waiting', pending: q, agent: 'codex' });
    expect(legacyAlert({ kind: 'question', question: 'Which?' }, st, '', s)).toMatchObject({ title: 'Codex · Question', subtitle: '', body: 'Which?\n1. A\n2. B' });
    expect(plainText('# Done\n\n```ts\nx\n```\n[link](http://x) **b**')).toBe('Done\n\nx\n\nlink b');
    expect(legacyAlert({ kind: 'waiting' }, st, 'Main', session('s', { agent: '' }))).toMatchObject({ title: 'Agent · Waiting for you', body: 'Agent session' });
  });
});

describe('bounds on what the relay sends and keeps for v1 windows', () => {
  const open = (v: ReturnType<typeof viewer>, sessionId = 's1') => {
    v.send({ t: 'open', producerId: 'dev1:env1', sessionId });
    return v.conn.take<{ t: string }>().filter((m) => m.t === 'backlog').length;
  };

  it('rate limits opens per viewer', () => {
    const { relay, advance } = streamed({ legacyOpenRateLimit: { count: 2, windowMs: 1_000 } });
    const v = viewer(relay);
    v.conn.take();
    expect([open(v), open(v), open(v)]).toEqual([1, 1, 0]);
    // Another viewer has its own budget.
    const w = viewer(relay);
    w.conn.take();
    expect(open(w)).toBe(1);
    advance(1_000);
    expect(open(v)).toBe(1);
  });

  it('one replay of a session at a time, until the viewer has written it out', () => {
    const { relay } = streamed();
    const v = viewer(relay);
    v.conn.take();
    v.conn.pending = 500;
    expect(open(v)).toBe(1);
    // Still going out: the same session again is refused, another one is not.
    expect(open(v)).toBe(0);
    expect(open(v, 's1/a1')).toBe(1);
    v.conn.pending = 0;
    expect(open(v)).toBe(1);
  });

  it('no replay to a viewer whose outgoing buffer is over the limit', () => {
    const { relay } = streamed({ maxViewerBuffered: 1_000 });
    const v = viewer(relay);
    v.conn.take();
    v.conn.pending = 1_001;
    expect(open(v)).toBe(0);
    v.conn.pending = 1_000;
    expect(open(v)).toBe(1);
  });

  it('counts the tree, sessions and command lists in the budget, and refuses what does not fit', () => {
    const logs: string[] = [];
    const { relay } = setup({ legacyLimits: { bytes: 2_000 }, log: (m) => logs.push(m) });
    const p = producer(relay);
    const v = viewer(relay);
    v.conn.take();
    p.send(tree);
    p.send({ t: 'session', session: session('s1') });
    // Items make room for state: the oldest go.
    p.send({ t: 'items', sessionId: 's1', items: Array.from({ length: 20 }, (_, i) => item(i + 1, { text: 'x'.repeat(100) })) });
    const big = { t: 'tree', workspaces: [{ id: 'ws1', name: 'y'.repeat(3_000), panes: [] }] };
    p.send(big);
    p.send({ t: 'session', session: session('s2', { title: 'z'.repeat(3_000) }) });
    p.send({ t: 'commands', sessionId: 's1', commands: [{ name: 'c', source: 'user', description: 'd'.repeat(3_000) }] });
    // Refused ones are neither kept nor forwarded.
    expect(v.conn.take<{ msg: { t: string } }>().map((m) => m.msg.t)).toEqual(['tree', 'session', 'items']);
    expect(logs.filter((l) => l.includes('over the copy')).length).toBe(1);
    const late = viewer(relay);
    const frames = late.conn.take<{ msg?: { t: string; workspaces?: { name: string }[]; session?: Session } }>();
    expect(frames.find((f) => f.msg?.t === 'tree')?.msg?.workspaces?.[0].name).toBe('Proj');
    expect(frames.filter((f) => f.msg?.t === 'session').map((f) => f.msg?.session?.id)).toEqual(['s1']);
    late.send({ t: 'open', producerId: 'dev1:env1', sessionId: 's1' });
    const items = late.conn.take<{ items: Item[] }>()[0].items;
    expect(items.length).toBeLessThan(20);
    expect(items.at(-1)!.seq).toBe(20);
  });

  it('keeps all of one user\'s copies under the user budget, trimming the largest sessions of any window', () => {
    const pool = new LegacyPool(3_000);
    const a = new LegacyStore({}, pool);
    const b = new LegacyStore({}, pool);
    a.putSession(session('a1'));
    b.putSession(session('b1'));
    a.putItems('a1', Array.from({ length: 10 }, (_, i) => item(i + 1, { text: 'x'.repeat(200) })), false);
    b.putItems('b1', Array.from({ length: 4 }, (_, i) => item(i + 1, { text: 'x'.repeat(200) })), false);
    expect(pool.used).toBeLessThanOrEqual(3_000);
    expect(pool.used).toBe(a.heldBytes + b.heldBytes);
    // The other window's larger session paid for it.
    expect(a.items.get('a1')!.length).toBeLessThan(10);
    expect(b.items.get('b1')).toHaveLength(4);
    // State past the user budget is refused even when the window's own budget has room.
    expect(b.putSession(session('b2', { title: 'z'.repeat(3_000) })).ok).toBe(false);
    a.release();
    expect(pool.used).toBe(b.heldBytes);
    expect(pool.stores.size).toBe(1);
  });

  it('releases a window\'s bytes when it goes or is replaced, in the relay', () => {
    const { relay } = setup({ legacyUserBytes: 3_000 });
    const p = producer(relay);
    p.send(tree);
    p.send({ t: 'session', session: session('s1') });
    p.send({ t: 'items', sessionId: 's1', items: Array.from({ length: 10 }, (_, i) => item(i + 1, { text: 'x'.repeat(200) })) });
    // A replacing socket and a closed one leave nothing behind: a new window can use the whole budget.
    producer(relay).link.onClose();
    const q = producer(relay, 1, 'user_a', 'dev2', 'env1');
    q.send({ t: 'session', session: session('s9', { title: 'z'.repeat(2_000) }) });
    const v = viewer(relay);
    expect(v.conn.take<{ producerId?: string; msg?: { t: string } }>().filter((f) => f.msg?.t === 'session').map((f) => f.producerId)).toEqual(['dev2:env1']);
  });

  it('closes a v1 window past the per-user count; v2 windows and other users are not counted', () => {
    const { relay } = setup({ legacyWindows: 2 });
    producer(relay, 1, 'user_a', 'd1');
    producer(relay, 1, 'user_a', 'd2');
    producer(relay, 2, 'user_a', 'd3');
    producer(relay, 1, 'user_b', 'd4');
    // The same window reconnecting replaces itself and is not one more.
    expect(producer(relay, 1, 'user_a', 'd2').conn.closed).toBeNull();
    const extra = producer(relay, 1, 'user_a', 'd5');
    expect(extra.conn.closed).toEqual({ code: CLOSE.tooManyLegacy, reason: 'more than 2 windows on an old SplitGrid Lite: update it' });
    expect(relay.stats()).toMatchObject({ online: 4, legacy: 3 });
  });
});
