import { describe, expect, it } from 'vitest';
import type { Resumable, SlashCommand } from '../lib/protocol';
import { filterCommands, filterResumable, pickCommand, relativeTime, resumeQuery, slashQuery, withResume } from '../lib/slash';

const cmd = (name: string, args?: string): SlashCommand => ({ name, source: 'builtin', ...(args ? { args } : {}) });
const list = ['clear', 'compact', 'context', 'init', 'review', 'security-review', 'tools:Review-pr'].map((n) => cmd(n));

describe('slash menu', () => {
  it('opens only while the name after a leading / is typed', () => {
    expect(slashQuery('')).toBeNull();
    expect(slashQuery('hello /x')).toBeNull();
    expect(slashQuery('/')).toBe('');
    expect(slashQuery('/rev')).toBe('rev');
    expect(slashQuery('/review ')).toBeNull();
    expect(slashQuery('/review\n')).toBeNull();
  });

  it('filters by prefix, then substring, case-insensitive, keeping list order', () => {
    expect(filterCommands(list, '')).toEqual(list);
    expect(filterCommands(list, 'REV').map((c) => c.name)).toEqual(['review', 'security-review', 'tools:Review-pr']);
    expect(filterCommands(list, 'co').map((c) => c.name)).toEqual(['compact', 'context']);
    expect(filterCommands(list, 'ont').map((c) => c.name)).toEqual(['context']);
    expect(filterCommands(list, 'zzz')).toEqual([]);
  });

  it('fills /name, with a trailing space when the command takes arguments', () => {
    expect(pickCommand('/co', cmd('compact', '[instructions]'))).toBe('/compact ');
    expect(pickCommand('/co', cmd('context'))).toBe('/context');
    expect(pickCommand('/', cmd('review'))).toBe('/review');
    // The "/" button on a draft that has text: the command goes in front.
    expect(pickCommand('fix the tests', cmd('review', '[pr]'))).toBe('/review fix the tests');
    expect(pickCommand('fix the tests', cmd('review'))).toBe('/review fix the tests');
    expect(pickCommand('', cmd('review'))).toBe('/review');
    // A draft that already has arguments keeps them.
    expect(pickCommand('/rev 12', cmd('review'))).toBe('/review 12');
  });
});

describe('resume picker', () => {
  const entries: Resumable[] = [
    { id: 'a1b2-0001', title: 'Fix the login redirect', updatedAt: 3, prompts: 4 },
    { id: 'c3d4-0002', title: 'Add CSV export', updatedAt: 2 },
    { id: 'e5f6-0003', title: 'Login page copy', updatedAt: 1 },
  ];

  it('opens after "/resume " and takes the rest as the filter', () => {
    expect(resumeQuery('/resume')).toBeNull();
    expect(resumeQuery('/resumes ')).toBeNull();
    expect(resumeQuery(' /resume ')).toBeNull();
    expect(resumeQuery('/resume ')).toBe('');
    expect(resumeQuery('/resume  login ')).toBe('login');
    expect(resumeQuery('/resume\tcsv')).toBe('csv');
  });

  it('filters by title, or by a pasted id prefix, keeping list order', () => {
    expect(filterResumable(entries, '')).toEqual(entries);
    expect(filterResumable(entries, 'LOGIN').map((r) => r.id)).toEqual(['a1b2-0001', 'e5f6-0003']);
    expect(filterResumable(entries, 'c3d4').map((r) => r.id)).toEqual(['c3d4-0002']);
    expect(filterResumable(entries, '0002')).toEqual([]);
    expect(filterResumable(entries, 'zzz')).toEqual([]);
  });

  it('adds /resume to the menu only when there is a list and the commands lack it', () => {
    const names = (l: SlashCommand[]) => l.map((c) => c.name);
    expect(withResume(list, undefined)).toBe(list);
    expect(names(withResume(list, []))).toEqual(['clear', 'compact', 'context', 'init', 'resume', 'review', 'security-review', 'tools:Review-pr']);
    expect(names(withResume([cmd('clear')], entries))).toEqual(['clear', 'resume']);
    const has = [cmd('resume', '[id]')];
    expect(withResume(has, entries)).toBe(has);
  });

  it('says how long ago, in calendar days past today', () => {
    const now = new Date(2026, 5, 10, 15, 0).getTime();
    const at = (d: number, h: number, m = 0) => new Date(2026, 5, d, h, m).getTime();
    expect(relativeTime(now + 5000, now)).toBe('just now');
    expect(relativeTime(now - 30_000, now)).toBe('just now');
    expect(relativeTime(now - 5 * 60_000, now)).toBe('5 min ago');
    expect(relativeTime(at(10, 9, 30), now)).toBe('5 h ago');
    expect(relativeTime(at(9, 23), now)).toBe('yesterday');
    expect(relativeTime(at(9, 1), now)).toBe('yesterday');
    expect(relativeTime(at(6, 12), now)).toBe('4 days ago');
    expect(relativeTime(at(1, 12), now)).toBe('Jun 1');
    expect(relativeTime(new Date(2025, 11, 24).getTime(), now)).toBe('Dec 24, 2025');
    // Just after midnight, an hour ago is still minutes, not "yesterday".
    expect(relativeTime(at(9, 23, 50), at(10, 0, 20))).toBe('30 min ago');
  });
});
