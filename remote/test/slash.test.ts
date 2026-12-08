import { describe, expect, it } from 'vitest';
import type { SlashCommand } from '../lib/protocol';
import { filterCommands, pickCommand, slashQuery } from '../lib/slash';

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
