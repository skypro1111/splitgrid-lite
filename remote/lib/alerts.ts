// What a push says, from a window's `alert` frame. Lite decides when a session is worth one and writes its text
// (title, subtitle, body: the same as the iPhone app's own notifications); the relay adds how it is delivered.
import { createHash } from 'node:crypto';
import { ALERT_MAX, type Alert } from './protocol';

export interface AlertText {
  title: string;
  subtitle: string;
  body: string;
  /** Asks for the person (a permission or a question): may break through Focus. */
  urgent: boolean;
  /** The session, for a native push (the app opens it when the push is tapped); empty for a test. */
  producerId: string;
  workspaceId?: string;
  sessionId: string;
  kind?: string;
  /** The same for every alert of one session, so a newer one replaces the older. */
  thread: string;
}

/** Most characters of a push's body (APNs takes 4 KB in all). */
export const BODY_MAX = ALERT_MAX.body;

export function alertText(alert: Alert, producerId: string): AlertText {
  const thread = createHash('sha256').update(`${producerId}\n${alert.sessionId}`).digest('hex').slice(0, 32);
  return {
    title: alert.title,
    subtitle: alert.subtitle,
    body: alert.body,
    urgent: alert.kind === 'permission' || alert.kind === 'question',
    producerId,
    workspaceId: alert.workspaceId,
    sessionId: alert.sessionId,
    kind: alert.kind,
    thread,
  };
}
