import { describe, expect, it } from 'vitest';
import { answerable, buildAnswers, chooseOther, cmdErrorText, emptyForm, isAnswered, toggle } from '../lib/answer';
import type { Pending } from '../lib/protocol';

type Q = Extract<Pending, { kind: 'question' }>['questions'][number];
const opts = (n: number) => Array.from({ length: n }, (_, i) => ({ label: `o${i + 1}` }));
const single: Q = { question: 'One?', options: opts(3) };
const multi: Q = { question: 'Many?', multi: true, options: opts(4) };

describe('answer form', () => {
  it('single choice replaces the pick, multi choice toggles and keeps picks in order', () => {
    let [f] = emptyForm(1);
    f = toggle(single, f, 2);
    f = toggle(single, f, 3);
    expect(f.picks).toEqual([3]);
    let [m] = emptyForm(1);
    m = toggle(multi, m, 4);
    m = toggle(multi, m, 1);
    m = toggle(multi, m, 2);
    m = toggle(multi, m, 4);
    expect(m.picks).toEqual([1, 2]);
  });

  it('builds answers only when every question is answered', () => {
    let form = emptyForm(2);
    expect(buildAnswers([single, multi], form)).toBeNull();
    form = [toggle(single, form[0], 2), form[1]];
    expect(buildAnswers([single, multi], form)).toBeNull();
    form = [form[0], toggle(multi, toggle(multi, form[1], 3), 1)];
    expect(buildAnswers([single, multi], form)).toEqual([{ picks: [2] }, { picks: [1, 3] }]);
  });

  it('"Other" replaces the pick and needs text within 2 KiB', () => {
    let [f] = emptyForm(1);
    f = toggle(single, f, 1);
    f = chooseOther(f);
    expect(isAnswered(single, f)).toBe(false);
    f = { ...f, otherText: '  my own  ' };
    expect(buildAnswers([single], [f])).toEqual([{ picks: [], other: 'my own' }]);
    expect(isAnswered(single, { ...f, otherText: 'é'.repeat(1025) })).toBe(false);
    // Picking an option again leaves Other.
    expect(buildAnswers([single], [toggle(single, f, 3)])).toEqual([{ picks: [3] }]);
  });

  it('is answerable only with a key and options a digit can reach', () => {
    const q = (qs: Q[], key?: string): Pending => ({ kind: 'question', questions: qs, ...(key ? { key } : {}) });
    expect(answerable(q([single, multi], 'k'))).toBe(true);
    expect(answerable(q([single, multi]))).toBe(false);
    expect(answerable(q([{ question: 'x', options: opts(10) }], 'k'))).toBe(false);
    expect(answerable(q([], 'k'))).toBe(false);
    expect(answerable({ kind: 'permission', key: 'k', tool: 'Bash', summary: 'ls' })).toBe(true);
    expect(answerable({ kind: 'permission', tool: 'Bash', summary: 'ls' })).toBe(false);
  });

  it('turns error codes into readable words', () => {
    expect(cmdErrorText('stale_pending')).toMatch(/changed or was already answered/);
    expect(cmdErrorText('bad_answer')).toMatch(/doesn't fit/);
    expect(cmdErrorText('unknown_launcher')).toMatch(/no longer offers this launcher/);
    expect(cmdErrorText('unknown_workspace')).toMatch(/no longer open/);
    expect(cmdErrorText('unsupported_agent')).toMatch(/only for Claude Code/);
    expect(cmdErrorText('control is off in this window')).toBe('Control is off in this window.');
    expect(cmdErrorText(undefined)).toMatch(/refused/);
  });
});

describe('workspace error texts', () => {
  it('words bad_folder and bad_name', () => {
    expect(cmdErrorText('bad_folder')).toMatch(/folder/i);
    expect(cmdErrorText('bad_name: too long')).toMatch(/1 to 100/);
  });
});
