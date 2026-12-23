import { describe, expect, it } from 'vitest';
import type { Session, Task } from '../lib/protocol';
import { elapsed, runningTasks, taskCounts, taskStateLabel, taskSummary } from '../lib/tasks';

const sess = (tasks: Task[] | undefined, state = 'working'): Session => ({
  id: 's1',
  paneId: 'p1',
  workspaceId: 'w1',
  agent: 'claude',
  state,
  startedAt: 1,
  updatedAt: 1,
  pending: null,
  tasks,
});
const task = (id: string, kind: string, state: string, over: Partial<Task> = {}): Task => ({ id, kind, title: id, state, ...over });

describe('session tasks', () => {
  it('counts running subagents and shells, and the finished ones', () => {
    const s = sess([task('a', 'subagent', 'running'), task('b', 'subagent', 'running'), task('c', 'shell', 'running'), task('d', 'shell', 'done'), task('e', 'subagent', 'failed')]);
    expect(taskCounts(s)).toEqual({ subagents: 2, shells: 1, other: 0, finished: 2, unknown: 0 });
    expect(taskSummary(s)).toBe('2 subagents · 1 shell running · 2 finished');
    expect(taskSummary(sess([task('a', 'shell', 'killed')]))).toBe('1 finished');
    expect(taskSummary(sess([task('a', 'workflow', 'running')]))).toBe('1 task running');
  });

  it('a session without tasks (an older producer) has none', () => {
    expect(taskSummary(sess(undefined))).toBeNull();
    expect(taskSummary(sess([]))).toBeNull();
    expect(runningTasks(sess(undefined))).toEqual([]);
  });

  it('nothing of an ended session counts as running', () => {
    const s = sess([task('a', 'shell', 'running')], 'ended');
    expect(runningTasks(s)).toEqual([]);
    expect(taskSummary(sess([task('a', 'shell', 'running'), task('b', 'shell', 'done')], 'ended'))).toBe('1 unknown · 1 finished');
    expect(elapsed(task('a', 'shell', 'running', { startedAt: 0 }), 60_000, true)).toBeNull();
    expect(taskStateLabel(s.tasks![0], s)).toBe('unknown');
    expect(taskStateLabel(s.tasks![0], sess(s.tasks))).toBe('running');
  });

  it('elapsed runs to now while running, to the end after, and never goes negative', () => {
    expect(elapsed(task('a', 'shell', 'running', { startedAt: 1000 }), 46_000)).toBe('45s');
    expect(elapsed(task('a', 'shell', 'done', { startedAt: 0, endedAt: 185_000 }), 9e9)).toBe('3m 05s');
    expect(elapsed(task('a', 'shell', 'done', { startedAt: 0, endedAt: 3_720_000 }), 0)).toBe('1h 02m');
    expect(elapsed(task('a', 'shell', 'running', { startedAt: 50_000 }), 10_000)).toBe('0s');
    expect(elapsed(task('a', 'shell', 'running'), 10_000)).toBeNull();
    expect(elapsed(task('a', 'shell', 'done', { startedAt: 5 }), 10_000)).toBeNull();
  });
});
