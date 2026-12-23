import { describe, expect, it } from 'vitest';
import type { Item, ProducerState, Session, ToViewer } from '../lib/protocol';
import { buildTree, initialView, itemKey, splitSubs, viewReducer, type ViewState } from '../lib/viewstore';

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

  it("a parent's gone also drops its subagent sessions and their items", () => {
    const sessions = [sess('s1'), sess('s1/a', { parentId: 's1', taskId: 't1' }), sess('s2')];
    let s = run([{ t: 'snapshot', producers: [producer({ sessions })] }, { t: 'backlog', producerId: 'd:e', sessionId: 's1/a', items: [item(1)] }]);
    s = run([{ t: 'fwd', producerId: 'd:e', msg: { t: 'gone', sessionId: 's1' } }], s);
    expect(s.producers['d:e'].sessions.map((x) => x.id)).toEqual(['s2']);
    expect(s.items[itemKey('d:e', 's1/a')]).toBeUndefined();
    expect(s.loaded[itemKey('d:e', 's1/a')]).toBeUndefined();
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

  it('nests subagent sessions under their parent, never as rows of their own', () => {
    const sessions = [
      // A snapshot is sorted by updatedAt, so children can come before their parent.
      sess('s1/b', { parentId: 's1', taskId: 'tb', startedAt: 9, state: 'done' }),
      sess('s1/a', { parentId: 's1', taskId: 'ta', startedAt: 5, state: 'working' }),
      sess('s1/c', { parentId: 's1', taskId: 'tc', startedAt: 7, state: 'working' }),
      sess('s1', { startedAt: 1 }),
      sess('s2', { startedAt: 2, state: 'waiting' }),
      sess('x/a', { parentId: 'x', taskId: 'tx', startedAt: 3, paneId: 'p1' }),
    ];
    const [dev] = buildTree({ 'd:e': producer({ sessions }) });
    const env = dev.envs[0];
    const pane = env.workspaces[0].panes[0];
    // The orphan (parent unknown) stays reachable as a row; the children of s1 do not become rows.
    expect(pane.sessions.map((s) => s.id)).toEqual(['x/a', 's2', 's1']);
    expect(pane.subs.s1.map((s) => s.id)).toEqual(['s1/c', 's1/a', 's1/b']);
    expect(pane.subs.s2).toBeUndefined();
    expect(env.workspaces).toHaveLength(1);
    expect(env.sessionCount).toBe(3);
    expect(pane.waiting).toBe(1);
    const { running, finished } = splitSubs(pane.subs.s1);
    expect(running.map((s) => s.id)).toEqual(['s1/c', 's1/a']);
    expect(finished.map((s) => s.id)).toEqual(['s1/b']);
    // An ended parent's subagents are no longer read: all of them fold, whatever their last state.
    expect(splitSubs(pane.subs.s1, sess('s1', { state: 'ended' })).running).toEqual([]);
  });

  it('nests subagent sessions of a parent whose pane is not in the tree', () => {
    const sessions = [sess('s1', { paneId: 'gone' }), sess('s1/a', { parentId: 's1', taskId: 'ta', paneId: 'gone', startedAt: 4 })];
    const [dev] = buildTree({ 'd:e': producer({ workspaces: [], sessions }) });
    const ws = dev.envs[0].workspaces;
    expect(ws.map((w) => w.name)).toEqual(['Other']);
    expect(ws[0].panes[0].sessions.map((s) => s.id)).toEqual(['s1']);
    expect(ws[0].panes[0].subs.s1.map((s) => s.id)).toEqual(['s1/a']);
  });
});

describe('launchers and slash commands', () => {
  const pid = 'd:e';
  const hello = { t: 'hello' as const, v: 1 as const, producerId: pid, deviceId: 'd', deviceName: 'Mac', envId: 'e', envName: 'Env', control: true };
  const cmds = [{ name: 'compact', source: 'builtin' }];

  it('takes launchers from hello and keeps commands per session until the session or the window goes', () => {
    let s = run([
      { t: 'snapshot', producers: [producer({ sessions: [sess('s1'), sess('s1/a', { parentId: 's1' }), sess('s2')] })] },
      { t: 'fwd', producerId: pid, msg: { ...hello, launchers: [{ cmd: 'ccc', agent: 'claude' }] } },
      { t: 'fwd', producerId: pid, msg: { t: 'commands', sessionId: 's1', commands: cmds } },
      { t: 'fwd', producerId: pid, msg: { t: 'commands', sessionId: 's1/a', commands: cmds } },
      { t: 'fwd', producerId: pid, msg: { t: 'commands', sessionId: 's2', commands: cmds } },
    ]);
    expect(s.producers[pid].launchers).toEqual([{ cmd: 'ccc', agent: 'claude' }]);
    expect(Object.keys(s.producers[pid].commands ?? {})).toEqual(['s1', 's1/a', 's2']);
    // A repeated hello keeps them and replaces the launchers.
    s = run([{ t: 'fwd', producerId: pid, msg: hello }], s);
    expect(s.producers[pid].launchers).toBeUndefined();
    expect(Object.keys(s.producers[pid].commands ?? {})).toHaveLength(3);
    s = run([{ t: 'fwd', producerId: pid, msg: { t: 'gone', sessionId: 's1' } }], s);
    expect(Object.keys(s.producers[pid].commands ?? {})).toEqual(['s2']);
    // A hello after offline starts the window afresh.
    s = run([{ t: 'offline', producerId: pid }, { t: 'fwd', producerId: pid, msg: hello }], s);
    expect(s.producers[pid].commands).toBeUndefined();
  });

  it('keeps the resumable list with the commands, until a frame without one, the session or the window goes', () => {
    const resumable = [{ id: 'old-1', title: 'Earlier work', updatedAt: 5, prompts: 2 }];
    let s = run([
      { t: 'snapshot', producers: [producer({ sessions: [sess('s1'), sess('s2')], resumable: { s2: resumable } })] },
      { t: 'fwd', producerId: pid, msg: { t: 'commands', sessionId: 's1', commands: cmds, resumable } },
    ]);
    expect(s.producers[pid].resumable).toEqual({ s1: resumable, s2: resumable });
    s = run([{ t: 'fwd', producerId: pid, msg: { t: 'commands', sessionId: 's2', commands: cmds } }], s);
    expect(s.producers[pid].resumable).toEqual({ s1: resumable });
    expect(s.producers[pid].commands?.s2).toEqual(cmds);
    s = run([{ t: 'fwd', producerId: pid, msg: hello }], s);
    expect(s.producers[pid].resumable).toEqual({ s1: resumable });
    s = run([{ t: 'fwd', producerId: pid, msg: { t: 'gone', sessionId: 's1' } }], s);
    expect(s.producers[pid].resumable ?? {}).toEqual({});
    s = run([{ t: 'fwd', producerId: pid, msg: { t: 'commands', sessionId: 's2', commands: cmds, resumable } }], s);
    s = run([{ t: 'offline', producerId: pid }, { t: 'fwd', producerId: pid, msg: hello }], s);
    expect(s.producers[pid].resumable).toBeUndefined();
  });

  it('lists workspaces without sessions too, and marks the Other group', () => {
    const p = producer({
      workspaces: [...producer().workspaces, { id: 'w2', name: 'Empty', panes: [] }],
      sessions: [sess('s1'), sess('x', { paneId: 'gone' })],
    });
    const [dev] = buildTree({ [pid]: p });
    expect(dev.envs[0].workspaces.map((w) => [w.name, w.panes.length, w.real])).toEqual([
      ['W', 1, true],
      ['Empty', 0, true],
      ['Other', 1, false],
    ]);
  });
});

describe('workspace management state', () => {
  it('keeps the data of a cmdResult on the command, readable by its id', () => {
    let s = viewReducer(initialView, { type: 'cmdSent', id: 'c1', action: 'listDir', at: 5 });
    s = viewReducer(s, { type: 'cmdSent', id: 'c2', action: 'wsCreate', at: 6 });
    s = viewReducer(s, { type: 'cmdSent', id: 'c3', action: 'wsRename', at: 7 });
    expect(s.cmds.c1).toEqual({ state: 'pending', action: 'listDir', at: 5 });
    const listing = { path: '/h/u', parent: '/h', home: '/h/u', dirs: ['a'] };
    s = run(
      [
        { t: 'cmdResult', id: 'c1', ok: true, data: listing },
        { t: 'cmdResult', id: 'c2', ok: true, data: { workspaceId: 'w9' } },
        { t: 'cmdResult', id: 'c3', ok: false, error: 'bad_name' },
      ],
      s,
    );
    expect(s.cmds.c1).toEqual({ state: 'ok', action: 'listDir', at: 5, data: listing });
    expect(s.cmds.c2.data).toEqual({ workspaceId: 'w9' });
    expect(s.cmds.c3).toEqual({ state: 'error', error: 'bad_name', action: 'wsRename', at: 7 });
    expect('data' in s.cmds.c3).toBe(false);
  });

  it('carries the folder and the active mark into the tree, and lists workspaces without panes', () => {
    const p = producer({
      workspaces: [
        { id: 'w1', name: 'W', cwd: '/src/w', active: true, panes: [{ id: 'p1', title: 'P', sessionIds: ['s2', 's1'] }] },
        { id: 'w2', name: 'Empty', panes: [] },
      ],
    });
    const [d] = buildTree({ [p.producerId]: p });
    expect(d.envs[0].workspaces.map((w) => ({ id: w.id, cwd: w.cwd, active: w.active, panes: w.panes.length }))).toEqual([
      { id: 'w1', cwd: '/src/w', active: true, panes: 1 },
      { id: 'w2', cwd: undefined, active: undefined, panes: 0 },
    ]);
  });

  it('prunes old completed cmds once over the cap while keeping pending and recent ones', () => {
    let s = initialView;
    s = viewReducer(s, { type: 'cmdSent', id: 'pending-0', action: 'prompt', at: 0 });
    for (let i = 1; i <= 110; i++) {
      const id = `c${i}`;
      s = viewReducer(s, { type: 'cmdSent', id, action: 'listDir', at: i });
      s = viewReducer(s, { type: 'msg', msg: { t: 'cmdResult', id, ok: true, data: { path: '/', home: '/', dirs: [] } } });
    }
    expect(s.cmds['pending-0']?.state).toBe('pending');
    expect(s.cmds.c110?.state).toBe('ok');
    expect(s.cmds.c1).toBeUndefined();
    expect(Object.keys(s.cmds).length).toBeLessThanOrEqual(100);
  });
});
