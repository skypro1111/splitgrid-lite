// Folder paths in the folder picker (PROTOCOL.md `listDir`): shown with `~` for the home folder, split into
// breadcrumbs. Pure, shared by the UI and tests.

/** `/Users/me/src` → `~/src` when it is under the home folder. */
export function tildePath(path: string, home: string | undefined): string {
  if (!home || home === '/') return path;
  const h = home.replace(/\/+$/, '');
  if (path === h) return '~';
  if (path.startsWith(`${h}/`)) return `~${path.slice(h.length)}`;
  return path;
}

export const joinPath = (dir: string, name: string) => (dir.endsWith('/') ? dir + name : `${dir}/${name}`);

/** The crumbs of a listed folder: `~` and what follows when under home, else `/` and the segments. */
export function crumbs(path: string, home: string): { label: string; path: string }[] {
  const h = home.replace(/\/+$/, '');
  const underHome = h && h !== '/' && (path === h || path.startsWith(`${h}/`));
  const out: { label: string; path: string }[] = [];
  let base: string;
  let rest: string;
  if (underHome) {
    out.push({ label: '~', path: h });
    base = h;
    rest = path.slice(h.length);
  } else {
    out.push({ label: '/', path: '/' });
    base = '';
    rest = path;
  }
  for (const seg of rest.split('/').filter(Boolean)) {
    base = `${base}/${seg}`;
    out.push({ label: seg, path: base });
  }
  return out;
}
