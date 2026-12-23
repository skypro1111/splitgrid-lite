// Answering a Claude Code dialog from the web (PROTOCOL.md, `permission` and `answer`): the form's state, the
// `answers` it turns into, and readable words for the errors Lite sends back. Pure, shared by the UI and tests.
import { MAX_OTHER_BYTES, type Answer, type Pending } from './protocol';

type Question = Extract<Pending, { kind: 'question' }>['questions'][number];

/** One question's state in the form: picked option numbers (1-based) and, for single choice, "Other" text. */
export interface QuestionForm {
  picks: number[];
  /** Single choice only: "Other…" is selected (the picks are then empty). */
  other: boolean;
  otherText: string;
}

export const emptyForm = (n: number): QuestionForm[] => Array.from({ length: n }, () => ({ picks: [], other: false, otherText: '' }));

/** Lite types one digit per option, and "Other" is the digit after the last option. */
export const MAX_OPTIONS = 9;
export const canTypeOther = (q: Question) => !q.multi && q.options.length < MAX_OPTIONS;

/** Whether the web can answer this pending: Claude Code (it has a `key`), and every option reachable by a digit. */
export function answerable(p: Pending): boolean {
  if (!p.key) return false;
  if (p.kind === 'permission') return true;
  return p.questions.length > 0 && p.questions.every((q) => q.options.length <= MAX_OPTIONS && (q.options.length > 0 || canTypeOther(q)));
}

export const utf8Bytes = (s: string) => new TextEncoder().encode(s).length;

/** Picks an option: single choice replaces the pick (and leaves "Other"), multi choice toggles it. */
export function toggle(q: Question, f: QuestionForm, n: number): QuestionForm {
  if (q.multi) return { ...f, picks: f.picks.includes(n) ? f.picks.filter((x) => x !== n) : [...f.picks, n].sort((a, b) => a - b) };
  return { ...f, picks: [n], other: false };
}

export function chooseOther(f: QuestionForm): QuestionForm {
  return { ...f, picks: [], other: true };
}

export function isAnswered(q: Question, f: QuestionForm): boolean {
  if (q.multi) return f.picks.length > 0;
  if (f.other) return canTypeOther(q) && f.otherText.trim().length > 0 && utf8Bytes(f.otherText) <= MAX_OTHER_BYTES;
  return f.picks.length === 1;
}

/** The `answers` of an `answer` command, or null while some question is unanswered. */
export function buildAnswers(questions: Question[], form: QuestionForm[]): Answer[] | null {
  if (questions.length === 0 || form.length !== questions.length) return null;
  if (!questions.every((q, i) => isAnswered(q, form[i]))) return null;
  return questions.map((q, i) => {
    const f = form[i];
    if (!q.multi && f.other) return { picks: [], other: f.otherText.trim() };
    return { picks: [...f.picks] };
  });
}

/** Readable words for a command error; Lite's codes (`stale_pending`, …) may carry detail after them. */
export function cmdErrorText(error: string | undefined): string {
  const e = (error ?? '').trim();
  if (!e) return 'The window refused it.';
  if (e.startsWith('stale_pending')) return 'The question changed or was already answered. Check the current one and try again.';
  if (e.startsWith('bad_answer')) return "That answer doesn't fit the question (an option number is out of range). Pick again.";
  if (e.startsWith('unsupported_agent')) return 'Answering from the web works only for Claude Code sessions.';
  if (e.startsWith('unknown_launcher')) return 'The window no longer offers this launcher. Check Settings → Remote in SplitGrid Lite.';
  if (e.startsWith('unknown_workspace')) return 'This workspace is no longer open in the window.';
  if (e.startsWith('bad_folder')) return "That folder doesn't exist or can't be read.";
  if (e.startsWith('bad_name')) return 'The name must be 1 to 100 characters.';
  if (e.startsWith('unknown_pane')) return 'This pane is no longer open in the window.';
  if (e.startsWith('session_ended')) return "This session no longer runs in its pane (the agent exited or switched to another session). Open the pane's current session.";
  if (e.startsWith('pane_gone')) return 'Its pane was closed in SplitGrid Lite.';
  if (e.startsWith('control_disabled')) return 'Control is off for this window (Settings → Remote in SplitGrid Lite).';
  if (e.startsWith('unknown_session')) return 'The window no longer shows this session.';
  return e.charAt(0).toUpperCase() + e.slice(1) + (/[.!?]$/.test(e) ? '' : '.');
}
