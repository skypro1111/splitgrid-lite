import { describe, expect, it } from 'vitest';
import { crumbs, joinPath, tildePath } from '../lib/dirpath';

describe('folder paths', () => {
  it('shows paths under home with ~', () => {
    expect(tildePath('/Users/u', '/Users/u')).toBe('~');
    expect(tildePath('/Users/u/src/a', '/Users/u/')).toBe('~/src/a');
    expect(tildePath('/Users/uu', '/Users/u')).toBe('/Users/uu');
    expect(tildePath('/tmp', '/')).toBe('/tmp');
    expect(tildePath('/tmp', undefined)).toBe('/tmp');
  });

  it('joins a folder and a name', () => {
    expect(joinPath('/', 'tmp')).toBe('/tmp');
    expect(joinPath('/a', 'b c')).toBe('/a/b c');
  });

  it('splits into crumbs from ~ or from /', () => {
    expect(crumbs('/Users/u/src/a', '/Users/u')).toEqual([
      { label: '~', path: '/Users/u' },
      { label: 'src', path: '/Users/u/src' },
      { label: 'a', path: '/Users/u/src/a' },
    ]);
    expect(crumbs('/Users/u', '/Users/u')).toEqual([{ label: '~', path: '/Users/u' }]);
    expect(crumbs('/', '/Users/u')).toEqual([{ label: '/', path: '/' }]);
    expect(crumbs('/tmp/x', '/Users/u')).toEqual([
      { label: '/', path: '/' },
      { label: 'tmp', path: '/tmp' },
      { label: 'x', path: '/tmp/x' },
    ]);
  });
});
