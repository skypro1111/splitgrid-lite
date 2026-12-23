// A session's subagents and background shells (Session.tasks, PROTOCOL.md): counts and labels for the UI.
import type { Session, Task } from './protocol';

export const isRunning = (t: Task) => t.state === 'running';

/** Tasks still running. An ended session's transcript is no longer read, so nothing of it counts as running. */
export function runningTasks(s: Session): Task[] {
  if (s.state === 'ended') return [];
  return (s.tasks ?? []).filter(isRunning);
}

export interface TaskCounts {
  subagents: number;
  shells: number;
  other: number;
  finished: number;
  /** Marked running in a session that has ended: whether it still runs is not known. */
  unknown: number;
}

export function taskCounts(s: Session): TaskCounts {
  const running = runningTasks(s);
  const n = (k: string) => running.filter((t) => t.kind === k).length;
  const subagents = n('subagent');
  const shells = n('shell');
  const all = s.tasks ?? [];
  const unknown = s.state === 'ended' ? all.filter(isRunning).length : 0;
  return { subagents, shells, other: running.length - subagents - shells, finished: all.length - running.length - unknown, unknown };
}

const plural = (n: number, one: string, many: string) => `${n} ${n === 1 ? one : many}`;

/** "2 subagents · 1 shell running · 3 finished"; null when the session has no tasks. */
export function taskSummary(s: Session): string | null {
  if (!s.tasks?.length) return null;
  const c = taskCounts(s);
  const running = [
    c.subagents && plural(c.subagents, 'subagent', 'subagents'),
    c.shells && plural(c.shells, 'shell', 'shells'),
    c.other && plural(c.other, 'task', 'tasks'),
  ].filter(Boolean);
  const parts: string[] = [];
  if (running.length) parts.push(`${running.join(' · ')} running`);
  if (c.unknown) parts.push(`${c.unknown} unknown`);
  if (c.finished) parts.push(`${c.finished} finished`);
  return parts.join(' · ') || null;
}

/** What a task's state reads as; a "running" task of an ended session is no longer known. */
export function taskStateLabel(t: Task, s: Session): string {
  if (isRunning(t) && s.state === 'ended') return 'unknown';
  return t.state;
}

/** "45s", "3m 05s", "1h 02m": from start to end (or now while running); clamped at 0, since clocks differ.
 *  `sessionEnded`: a task still marked running has no known end. */
export function elapsed(t: Task, now: number, sessionEnded = false): string | null {
  if (t.startedAt === undefined) return null;
  const end = t.endedAt ?? (isRunning(t) && !sessionEnded ? now : undefined);
  if (end === undefined) return null;
  const sec = Math.max(0, Math.round((end - t.startedAt) / 1000));
  const pad = (n: number) => String(n).padStart(2, '0');
  if (sec < 60) return `${sec}s`;
  if (sec < 3600) return `${Math.floor(sec / 60)}m ${pad(sec % 60)}s`;
  return `${Math.floor(sec / 3600)}h ${pad(Math.floor(sec / 60) % 60)}m`;
}
