// The composer's slash-command menu (PROTOCOL.md `commands`): what is typed, what matches, what a pick fills in.
import type { Resumable, SlashCommand } from './protocol';

/** The text after a leading `/` while the command name is still being typed (no whitespace yet), else null. */
export function slashQuery(draft: string): string | null {
  if (!draft.startsWith('/')) return null;
  const q = draft.slice(1);
  return /\s/.test(q) ? null : q;
}

/** Commands whose name contains `query` (case-insensitive): prefix matches first, each group in list order. */
export function filterCommands(list: SlashCommand[], query: string): SlashCommand[] {
  const q = query.toLowerCase();
  if (!q) return list;
  const prefix: SlashCommand[] = [];
  const inner: SlashCommand[] = [];
  for (const c of list) {
    const n = c.name.toLowerCase();
    if (n.startsWith(q)) prefix.push(c);
    else if (n.includes(q)) inner.push(c);
  }
  return [...prefix, ...inner];
}

/** The draft after picking `c`: `/name` replaces the typed name (or goes in front of a draft without one), with a
 *  trailing space when the command takes arguments. */
export function pickCommand(draft: string, c: SlashCommand): string {
  const head = `/${c.name}${c.args ? ' ' : ''}`;
  if (!draft.startsWith('/')) return draft.trim() ? `${head}${c.args ? '' : ' '}${draft.trimStart()}` : head;
  const rest = draft.slice(1).replace(/^\S*/, '').replace(/^\s+/, '');
  return rest ? `/${c.name} ${rest}` : head;
}

/** Short label of a command's source. */
export const sourceLabel = (s: string) => (s ? s.slice(0, 12) : 'other');

// ── /resume: the second-level list of earlier sessions (PROTOCOL.md `resumable`) ──

/** The built-in that opens an earlier session; offered even when an older producer's list lacks it. */
export const RESUME_COMMAND: SlashCommand = { name: 'resume', description: 'Resume an earlier session of this project', source: 'builtin', args: '[session]' };

/** `commands`, with `/resume` added (in name order) when there is a resumable list and the commands lack it. */
export function withResume(commands: SlashCommand[], resumable: Resumable[] | undefined): SlashCommand[] {
  if (!resumable || commands.some((c) => c.name === RESUME_COMMAND.name)) return commands;
  const i = commands.findIndex((c) => c.name > RESUME_COMMAND.name);
  return i < 0 ? [...commands, RESUME_COMMAND] : [...commands.slice(0, i), RESUME_COMMAND, ...commands.slice(i)];
}

/** The filter typed after `/resume ` (trimmed; "" right after the space), else null. */
export function resumeQuery(draft: string): string | null {
  const m = /^\/resume\s([\s\S]*)$/.exec(draft);
  return m ? m[1].trim() : null;
}

/** Entries whose title contains `query` (case-insensitive), or whose id starts with it (a pasted id); list order. */
export function filterResumable(list: Resumable[], query: string): Resumable[] {
  const q = query.toLowerCase();
  if (!q) return list;
  return list.filter((r) => r.title.toLowerCase().includes(q) || r.id.toLowerCase().startsWith(q));
}

/** The prompt that opens `r`. */
export const resumePrompt = (r: Resumable) => `/resume ${r.id}`;

const DAY = 86_400_000;
const startOfDay = (t: number) => new Date(t).setHours(0, 0, 0, 0);

/** "just now", "5 min ago", "3 h ago" (today), "yesterday", "4 days ago", then "Mar 5" / "Mar 5, 2024". Local time. */
export function relativeTime(ts: number, now: number): string {
  const diff = now - ts;
  if (diff < 60_000) return 'just now';
  if (diff < 3_600_000) return `${Math.floor(diff / 60_000)} min ago`;
  const days = Math.round((startOfDay(now) - startOfDay(ts)) / DAY);
  if (days <= 0) return `${Math.floor(diff / 3_600_000)} h ago`;
  if (days === 1) return 'yesterday';
  if (days < 7) return `${days} days ago`;
  const d = new Date(ts);
  const sameYear = d.getFullYear() === new Date(now).getFullYear();
  return d.toLocaleDateString('en-US', { month: 'short', day: 'numeric', ...(sameYear ? {} : { year: 'numeric' }) });
}
