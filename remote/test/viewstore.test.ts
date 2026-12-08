import { describe, expect, it } from 'vitest';
import type { Item, ProducerState, Session, ToViewer } from '../lib/protocol';
import { buildTree, initialView, itemKey, viewReducer, type ViewState } from '../lib/viewstore';

const sess = (id: string, over: Partial<Session> = {}): Session => ({
  id,
  paneId: 'p1',
  workspaceId: 'w1',
  agent: 'claude',
  state: 'working',
  startedAt: 1,
  updatedAt: 1,
  pending: null,
  ...over,
});
const item = (seq: number): Item => ({ id: `i${seq}`, seq, kind: 'assistant', text: `m${seq}` });
const producer = (over: Partial<ProducerState> = {}): ProducerState => ({
  producerId: 'd:e',
  deviceId: 'd',
  deviceName: 'Mac',
  envId: 'e',
  envName: 'Env',
  online: true,
  control: true,
  workspaces: [{ id: 'w1', name: 'W', panes: [{ id: 'p1', title: 'P', sessionIds: ['s2', 's1'] }] }],
  sessions: [sess('s1', { startedAt: 1 }), sess('s2', { startedAt: 2, state: 'waiting' })],
  ...over,
});

const run = (msgs: ToViewer[], s: ViewState = initialView) => msgs.reduce((acc, msg) => viewReducer(acc, { type: 'msg', msg }), s);

describe('view reducer', () => {
  it('applies item deltas only on top of a loaded backlog', () => {
    const k = itemKey('d:e', 's1');
    let s = run([{ t: 'snapshot', producers: [producer()] }]);
    s = run([{ t: 'fwd', producerId: 'd:e', msg: { t: 'items', sessionId: 's1', items: [item(5)] } }], s);
    expect(s.items[k]).toBeUndefined();
    s = run([{ t: 'backlog', producerId: 'd:e', sessionId: 's1', items: [item(1), item(2)] }], s);
    s = run([{ t: 'backlog', producerId: 'd:e', sessionId: 's1', items: [item(3)], append: true }], s);
    s = run([{ t: 'fwd', producerId: 'd:e', msg: { t: 'items', sessionId: 's1', items: [item(4), item(2)] } }], s);
    expect(s.items[k].map((i) => i.seq)).toEqual([1, 2, 3, 4]);
    // A new snapshot (reconnect) invalidates the cache until the next backlog.
    s = run([{ t: 'snapshot', producers: [producer()] }], s);
    expect(s.loaded[k]).toBeUndefined();
    expect(s.items[k]).toHaveLength(4);
  });

  it('a hello after offline resets the window; offline greys it; removed drops it', () => {
    let s = run([{ t: 'snapshot', producers: [producer()] }, { t: 'offline', producerId: 'd:e' }]);
    expect(s.producers['d:e'].online).toBe(false);
    expect(s.producers['d:e'].sessions).toHaveLength(2);
    s = run(
      [{ t: 'fwd', producerId: 'd:e', msg: { t: 'hello', v: 1, producerId: 'd:e', deviceId: 'd', deviceName: 'Mac', envId: 'e', envName: 'Env', control: false } }],
      s,
    );
    expect(s.producers['d:e']).toMatchObject({ online: true, control: false, sessions: [], workspaces: [] });
    s = run([{ t: 'removed', producerId: 'd:e' }], s);
    expect(s.producers['d:e']).toBeUndefined();
  });

  it('a session update carries its tasks, and one without them clears none it never had', () => {
    const tasks = [{ id: 'b1', kind: 'shell', title: 'npm run dev', state: 'running', startedAt: 5, background: true }];
    let s = run([{ t: 'snapshot', producers: [producer()] }]);
    s = run([{ t: 'fwd', producerId: 'd:e', msg: { t: 'session', session: sess('s1', { tasks }) } }], s);
    expect(s.producers['d:e'].sessions.find((x) => x.id === 's1')?.tasks).toEqual(tasks);
    expect(s.producers['d:e'].sessions.find((x) => x.id === 's2')?.tasks).toBeUndefined();
    s = run([{ t: 'fwd', producerId: 'd:e', msg: { t: 'session', session: sess('s1', { tasks: [{ ...tasks[0], state: 'done', endedAt: 9 }] }) } }], s);
    expect(s.producers['d:e'].sessions.find((x) => x.id === 's1')?.tasks?.[0].state).toBe('done');
  });

  it('matches command results to sent commands', () => {
    let s = viewReducer(initialView, { type: 'cmdSent', id: 'c1', action: 'prompt', at: 0 });
    s = run([{ t: 'cmdResult', id: 'c1', ok: false, error: 'control is off' }, { t: 'cmdResult', id: 'zz', ok: true }], s);
    expect(s.cmds).toEqual({ c1: { state: 'error', error: 'control is off', action: 'prompt', at: 0 } });
  });
});

describe('tree grouping', () => {
  it('groups device → env → workspace → pane with waiting counts, newest first', () => {
    const other = producer({
      producerId: 'd:e2',
      envId: 'e2',
      envName: 'Second',
      online: false,
      workspaces: [],
      sessions: [sess('x', { paneId: 'gone', state: 'waiting' })],
    });
    const [dev] = buildTree({ 'd:e': producer(), 'd:e2': other });
    expect(dev.waiting).toBe(2);
    expect(dev.envs.map((e) => e.producer.envName)).toEqual(['Env', 'Second']);
    const pane = dev.envs[0].workspaces[0].panes[0];
    expect(pane.sessions.map((s) => s.id)).toEqual(['s2', 's1']);
    expect(pane.waiting).toBe(1);
    expect(dev.envs[1].workspaces[0].name).toBe('Other');
  });
});
