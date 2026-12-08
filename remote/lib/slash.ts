// The composer's slash-command menu (PROTOCOL.md `commands`): what is typed, what matches, what a pick fills in.
import type { SlashCommand } from './protocol';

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
