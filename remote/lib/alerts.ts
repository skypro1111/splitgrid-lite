// What a `session` update means for the person, if anything worth a notification. The same rules as the iPhone
// app's local notifications (SplitGridKit `sessionAlert`), so a push says what the app would have said.
import { createHash } from 'node:crypto';
import type { Session } from './protocol';

export type SessionAlert =
  | { kind: 'permission'; tool: string; summary: string }
  | { kind: 'question'; question: string }
  | { kind: 'waiting' }
  | { kind: 'finished' };

/**
 * It started waiting (for a permission or an answer), or it finished. Only changes of a known session count (never
 * a session the relay sees for the first time, as after a window's hello), and subagent sessions never do.
 */
export function sessionAlert(prev: Session | undefined, next: Session): SessionAlert | null {
  if (!prev || next.parentId !== undefined) return null;
  if (next.state === 'waiting') {
    const newWait = prev.state !== 'waiting' || (!prev.pending && !!next.pending) || prev.pending?.key !== next.pending?.key;
    if (!newWait) return null;
    const p = next.pending;
    if (p?.kind === 'permission') return { kind: 'permission', tool: p.tool, summary: p.summary };
    if (p?.kind === 'question') return { kind: 'question', question: p.questions[0]?.question ?? '' };
    return prev.state === 'waiting' ? null : { kind: 'waiting' };
  }
  if (next.state === 'done' && prev.state === 'working') return { kind: 'finished' };
  return null;
}

const AGENTS: Record<string, string> = { claude: 'Claude Code', antigravity: 'Antigravity', codex: 'Codex' };
const agentLabel = (a: string) => AGENTS[a] ?? (a ? a[0].toUpperCase() + a.slice(1) : 'Agent');

/** The link that opens a session in the iPhone app (its `splitgrid` URL scheme). */
export function sessionLink(producerId: string, sessionId: string): string {
  return `splitgrid://session?producer=${encodeURIComponent(producerId)}&session=${encodeURIComponent(sessionId)}`;
}

export interface AlertText {
  title: string;
  subtitle: string;
  body: string;
  /** Asks for the person (a permission or a question): may break through Focus. */
  urgent: boolean;
  /** Opens the session in the app. */
  url: string;
  /** The same for every alert of one session, so a newer one replaces the older. */
  thread: string;
}

const BODY_MAX = 400;
const clip = (s: string) => (s.length > BODY_MAX ? `${s.slice(0, BODY_MAX - 1)}…` : s);

export function alertText(alert: SessionAlert, session: Session, producerId: string, windowName: string): AlertText {
  const name = session.title || `${agentLabel(session.agent)} session`;
  let title: string;
  let body: string;
  switch (alert.kind) {
    case 'permission':
      title = 'Permission needed';
      body = `${name}: ${alert.summary || alert.tool}`;
      break;
    case 'question':
      title = `Question from ${agentLabel(session.agent)}`;
      body = alert.question ? `${name}: ${alert.question}` : name;
      break;
    case 'waiting':
      title = 'Waiting for you';
      body = name;
      break;
    case 'finished':
      title = 'Finished';
      body = name;
      break;
  }
  const thread = createHash('sha256').update(`${producerId}\n${session.id}`).digest('hex').slice(0, 32);
  return {
    title,
    subtitle: windowName,
    body: clip(body),
    urgent: alert.kind === 'permission' || alert.kind === 'question',
    url: sessionLink(producerId, session.id),
    thread,
  };
}
