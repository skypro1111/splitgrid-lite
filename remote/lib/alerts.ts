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

/** What a push says besides the alert itself, read when it is sent. */
export interface AlertContext {
  windowName: string;
  workspaceName: string;
  session: Session;
  /** The newest assistant message of the session, if the relay has one. */
  lastText: string;
}

export interface AlertText {
  title: string;
  subtitle: string;
  body: string;
  /** Asks for the person (a permission or a question): may break through Focus. */
  urgent: boolean;
  /** Opens the session in the app (Bark). */
  url: string;
  /** The session, for a native push (the app opens it when the push is tapped); empty for a test. */
  producerId: string;
  sessionId: string;
  /** The same for every alert of one session, so a newer one replaces the older. */
  thread: string;
  /** Pushes are grouped by window. */
  group: string;
}

/** Most characters of a push's text: APNs takes 4 KB, and the encrypted form is a third larger. */
export const BODY_MAX = 1200;

/** Markdown as plain text for a notification: no fences, emphasis marks, heading marks or link targets. */
/** Only this much of a message is looked at (a push shows far less): bounds the work on a huge reply. */
const SCAN_MAX = 4 * BODY_MAX;

export function plainText(md: string): string {
  return md
    .slice(0, SCAN_MAX)
    .replace(/^[ \t]*```[^\n]*$/gm, '')
    .replace(/^#{1,6}[ \t]+/gm, '')
    .replace(/!?\[([^\]\n]{0,500})\]\([^)\n]{0,2000}\)/g, '$1')
    .replace(/\*\*([^*\n]{1,500})\*\*/g, '$1')
    .replace(/__([^_\n]{1,500})__/g, '$1')
    .replace(/`([^`\n]+)`/g, '$1')
    .replace(/[ \t]+$/gm, '')
    .replace(/\n{3,}/g, '\n\n')
    .trim();
}

const clip = (s: string, max: number) => (s.length > max ? `${s.slice(0, max - 1).trimEnd()}…` : s);

/** What the alert is about, in a line or a few: the command asked for, the question and its options, or the reply. */
function content(alert: SessionAlert, ctx: AlertContext): string {
  const p = ctx.session.pending;
  switch (alert.kind) {
    case 'permission':
      return alert.summary ? `${alert.tool}: ${alert.summary}` : alert.tool;
    case 'question': {
      if (p?.kind !== 'question' || !p.questions.length) return alert.question;
      return p.questions
        .map((q) => [q.question, ...q.options.map((o, i) => `${i + 1}. ${o.label}`)].join('\n'))
        .join('\n\n');
    }
    case 'waiting':
    case 'finished':
      return plainText(ctx.lastText);
  }
}

const HEADLINE: Record<SessionAlert['kind'], string> = {
  permission: 'Permission needed',
  question: 'Question',
  waiting: 'Waiting for you',
  finished: 'Finished',
};

/**
 * Title: the agent and what happened ("Claude Code · Permission needed"). Subtitle: where (window › workspace).
 * Body: the session's title, then what it is about.
 */
export function alertText(alert: SessionAlert, ctx: AlertContext, producerId: string): AlertText {
  const s = ctx.session;
  const where = [ctx.windowName, ctx.workspaceName].filter(Boolean).join(' › ');
  const head = s.title?.trim() ?? '';
  const what = content(alert, ctx).trim();
  const body = [head, what].filter(Boolean).join('\n') || `${agentLabel(s.agent)} session`;
  const thread = createHash('sha256').update(`${producerId}\n${s.id}`).digest('hex').slice(0, 32);
  return {
    title: `${agentLabel(s.agent)} · ${HEADLINE[alert.kind]}`,
    subtitle: where,
    body: clip(body, BODY_MAX),
    urgent: alert.kind === 'permission' || alert.kind === 'question',
    url: sessionLink(producerId, s.id),
    producerId,
    sessionId: s.id,
    thread,
    group: ctx.windowName || 'SplitGrid',
  };
}
