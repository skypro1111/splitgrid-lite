'use client';

// Workspace management from the web (PROTOCOL.md "Workspace management"): the window header's "+ Workspace" form,
// a workspace row's "⋯" menu with inline rename, and the folder picker driven by `listDir`.
import { createContext, useContext, useEffect, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import { cmdErrorText } from '@/lib/answer';
import { MAX_WS_NAME, type DirListing } from '@/lib/protocol';
import { crumbs, joinPath, tildePath } from '@/lib/dirpath';
import type { CmdState, ConnStatus } from '@/lib/viewstore';

/** A command about a window's workspaces or folders (never tied to a session). */
export type WsCmdBody =
  | { action: 'wsCreate'; name?: string; cwd?: string }
  | { action: 'wsRename'; workspaceId: string; name: string }
  | { action: 'wsFolder'; workspaceId: string; cwd: string }
  | { action: 'wsClose'; workspaceId: string }
  | { action: 'wsActivate'; workspaceId: string }
  | { action: 'listDir'; path?: string };

export interface WsCmdApi {
  /** Sends a command to a window; its id, or null when the socket is not open. */
  send: (producerId: string, body: WsCmdBody) => string | null;
  cmds: Record<string, CmdState>;
  status: ConnStatus;
  /** Counts the socket's (re)opens: a command sent before the last one never gets its result. */
  epoch: number;
}

export const WsCmdContext = createContext<WsCmdApi | null>(null);

/** How long the page waits for a result before giving up (the relay itself gives up after 30 s). */
const CMD_WAIT_MS = 35_000;

type Tracked = { state: 'pending' | 'ok' | 'error'; error?: string; data?: CmdState['data']; action: WsCmdBody['action'] };

/** Sends commands for one window and follows the latest one: pending, ok (with its data) or error. A command that
 *  could not be sent, was lost with the socket, or got no answer in time ends as an error, never a spinner. */
export function useWsCmd(producerId: string) {
  const api = useContext(WsCmdContext);
  const [cur, setCur] = useState<{ id: string | null; action: WsCmdBody['action']; at: number; epoch: number } | null>(null);
  const [, tick] = useState(0);
  const run = (body: WsCmdBody) => {
    const id = api?.send(producerId, body) ?? null;
    setCur({ id, action: body.action, at: Date.now(), epoch: api?.epoch ?? 0 });
    return id;
  };
  const reset = () => setCur(null);
  let st: Tracked | null = null;
  if (cur) {
    const c = cur.id ? api?.cmds[cur.id] : undefined;
    if (cur.id === null) st = { state: 'error', error: 'not connected to the relay', action: cur.action };
    else if (c && c.state !== 'pending') st = { state: c.state, error: c.error, data: c.data, action: cur.action };
    else if (api && (api.status !== 'open' || api.epoch !== cur.epoch)) st = { state: 'error', error: 'the connection dropped; try again', action: cur.action };
    else if (Date.now() - cur.at >= CMD_WAIT_MS) st = { state: 'error', error: 'no answer from the window', action: cur.action };
    else st = { state: 'pending', action: cur.action };
  }
  const pending = st?.state === 'pending';
  useEffect(() => {
    if (!pending || !cur) return;
    const t = setTimeout(() => tick((n) => n + 1), Math.max(0, cur.at + CMD_WAIT_MS - Date.now()) + 50);
    return () => clearTimeout(t);
  }, [pending, cur]);
  return { st, run, reset, curId: cur?.id ?? null };
}

const isListing = (d: unknown): d is DirListing => typeof d === 'object' && d !== null && Array.isArray((d as DirListing).dirs) && typeof (d as DirListing).path === 'string';

function FolderIcon() {
  return (
    <svg viewBox="0 0 16 16" width="16" height="16" aria-hidden="true" className="fp-icon">
      <path d="M1.8 4.2c0-.6.5-1.1 1.1-1.1h3.3l1.4 1.5h5.5c.6 0 1.1.5 1.1 1.1v6.4c0 .6-.5 1.1-1.1 1.1H2.9c-.6 0-1.1-.5-1.1-1.1z" fill="none" stroke="currentColor" strokeWidth="1.2" strokeLinejoin="round" />
    </svg>
  );
}

/** A full-screen sheet on phones, a dialog on wide screens: browse the window's folders with `listDir` and pick
 *  one. Opens at `start` (falling back to home if that can't be listed). */
export function FolderPicker({ producerId, start, title, onPick, onClose }: { producerId: string; start?: string; title: string; onPick: (path: string) => void; onClose: () => void }) {
  const { st, run, curId } = useWsCmd(producerId);
  const [listing, setListing] = useState<DirListing | null>(null);
  const [typed, setTyped] = useState(start ?? '~');
  const [note, setNote] = useState<string | null>(null);
  const fellBack = useRef(false);
  const listRef = useRef<HTMLDivElement>(null);
  const load = (path?: string) => {
    setNote(null);
    run(path === undefined ? { action: 'listDir' } : { action: 'listDir', path });
  };
  useEffect(() => {
    load(start);
  }, []);

  // Only the latest request counts (an older listing arriving late is ignored, as it is not `curId`'s).
  const got = st?.state === 'ok' && isListing(st.data) ? st.data : null;
  const error = st?.state === 'error' ? st.error : st?.state === 'ok' && !got ? 'the window sent no listing' : null;
  useEffect(() => {
    if (!got) return;
    setListing(got);
    setTyped(tildePath(got.path, got.home));
    listRef.current?.scrollTo({ top: 0 });
  }, [got, curId]);
  useEffect(() => {
    // The folder it opened at is gone: show home instead, saying why.
    if (error && !listing && start !== undefined && !fellBack.current) {
      fellBack.current = true;
      const why = cmdErrorText(error);
      load();
      setNote(`Couldn't open ${start}: ${why} Showing your home folder.`);
    }
  }, [error, listing]);

  const dialog = useRef<HTMLDivElement>(null);
  useEffect(() => {
    dialog.current?.focus({ preventScroll: true });
  }, []);

  const loading = st?.state === 'pending';
  const go = () => {
    const p = typed.trim();
    if (p) load(p);
  };
  return createPortal(
    <div
      className="fp-backdrop"
      onClick={onClose}
      onKeyDown={(e) => {
        // Also keeps keys from reaching the menus and forms behind it (React bubbles them through the portal).
        e.stopPropagation();
        if (e.key === 'Escape') onClose();
      }}
    >
      <div className="fp" ref={dialog} tabIndex={-1} role="dialog" aria-modal="true" aria-label={title} onClick={(e) => e.stopPropagation()}>
        <div className="fp-head">
          <span className="fp-title">{title}</span>
          <button type="button" className="fp-x" onClick={onClose} aria-label="Cancel">
            ✕
          </button>
        </div>
        <form
          className="fp-path"
          onSubmit={(e) => {
            // React bubbles events through the portal: keep this from submitting a form the picker was opened from.
            e.preventDefault();
            e.stopPropagation();
            go();
          }}
        >
          <input
            className="fp-input mono"
            value={typed}
            onChange={(e) => setTyped(e.target.value)}
            placeholder="/path or ~/path"
            aria-label="Folder path"
            autoCapitalize="off"
            autoCorrect="off"
            spellCheck={false}
            maxLength={4096}
          />
          <button type="submit" className="fp-btn" disabled={!typed.trim()}>
            Go
          </button>
        </form>
        <div className="fp-nav">
          <button type="button" className="fp-btn" onClick={() => listing?.parent && load(listing.parent)} disabled={!listing?.parent} title="Parent folder">
            ↑ Up
          </button>
          <button type="button" className="fp-btn" onClick={() => load()} title="Home folder">
            ~
          </button>
          <nav className="fp-crumbs" aria-label="Current folder">
            {listing &&
              crumbs(listing.path, listing.home).map((c, i, all) =>
                i === all.length - 1 ? (
                  <span key={c.path} className="fp-crumb cur" aria-current="location">
                    {c.label}
                  </span>
                ) : (
                  <span key={c.path} className="fp-crumb-wrap">
                    <button type="button" className="fp-crumb" onClick={() => load(c.path)}>
                      {c.label}
                    </button>
                    {c.label !== '/' && <span className="fp-sep">/</span>}
                  </span>
                ),
              )}
          </nav>
        </div>
        {note && <div className="fp-note">{note}</div>}
        {error && (
          <div className="fp-err" role="alert">
            {cmdErrorText(error)}
          </div>
        )}
        <div className={`fp-list${loading ? ' loading' : ''}`} ref={listRef} aria-busy={loading}>
          {loading && !listing && (
            <div className="fp-empty">
              <span className="t-spawn-spin" aria-hidden="true" /> Loading…
            </div>
          )}
          {listing && listing.dirs.length === 0 && <div className="fp-empty">No subfolders</div>}
          {listing?.dirs.map((d) => (
            <button key={d} type="button" className="fp-row" onClick={() => load(joinPath(listing.path, d))} disabled={loading}>
              <FolderIcon />
              <span className="fp-name">{d}</span>
              <span className="fp-chev" aria-hidden="true">
                ›
              </span>
            </button>
          ))}
          {listing?.truncated && <div className="fp-empty">Only the first {listing.dirs.length} folders are shown. Type a path to go further.</div>}
        </div>
        <div className="fp-foot">
          {loading && listing && <span className="t-spawn-spin" aria-hidden="true" />}
          <span className="fp-chosen mono" title={listing?.path}>
            {listing ? tildePath(listing.path, listing.home) : ''}
          </span>
          <button type="button" className="btn" onClick={onClose}>
            Cancel
          </button>
          <button type="button" className="btn btn-send" disabled={!listing || loading} onClick={() => listing && onPick(listing.path)}>
            Use this folder
          </button>
        </div>
      </div>
    </div>,
    document.body,
  );
}

function Spin() {
  return <span className="t-spawn-spin" aria-hidden="true" />;
}

/** The window header's "+ Workspace" form: an optional name and folder, then `wsCreate`. Closes on success; the
 *  new workspace shows up in the tree. */
export function NewWorkspaceForm({ producerId, onClose }: { producerId: string; onClose: () => void }) {
  const { st, run } = useWsCmd(producerId);
  const [name, setName] = useState('');
  const [cwd, setCwd] = useState<string | null>(null);
  const [picking, setPicking] = useState(false);
  const input = useRef<HTMLInputElement>(null);
  useEffect(() => {
    input.current?.focus({ preventScroll: true });
  }, []);
  useEffect(() => {
    if (st?.state === 'ok') onClose();
  }, [st?.state, onClose]);
  const busy = st?.state === 'pending';
  const submit = () => {
    if (busy) return;
    const n = name.trim();
    run({ action: 'wsCreate', ...(n ? { name: n } : {}), ...(cwd ? { cwd } : {}) });
  };
  return (
    <form
      className="ws-form"
      aria-label="New workspace"
      onSubmit={(e) => {
        e.preventDefault();
        submit();
      }}
      onKeyDown={(e) => {
        if (e.key === 'Escape' && !picking) {
          e.stopPropagation();
          onClose();
        }
      }}
    >
      <div className="t-launch-head">
        <span>New workspace</span>
        <button type="button" className="t-launch-x" onClick={onClose} aria-label="Cancel">
          ✕
        </button>
      </div>
      <input
        ref={input}
        className="ws-input"
        value={name}
        onChange={(e) => setName(e.target.value)}
        maxLength={MAX_WS_NAME}
        placeholder={cwd ? 'Name (default: the folder’s name)' : 'Name (optional)'}
        aria-label="Workspace name"
      />
      <div className="ws-folder">
        <span className={`ws-folder-path mono${cwd ? '' : ' none'}`} title={cwd ?? undefined}>
          {cwd ?? 'No folder'}
        </span>
        {cwd && (
          <button type="button" className="t-launch-x" onClick={() => setCwd(null)} aria-label="Clear folder">
            ✕
          </button>
        )}
        <button type="button" className="ws-btn" onClick={() => setPicking(true)}>
          Folder…
        </button>
      </div>
      {st?.state === 'error' && (
        <div className="ws-err" role="alert">
          {cmdErrorText(st.error)}
        </div>
      )}
      <div className="ws-actions">
        <button type="submit" className="ws-btn primary" disabled={busy}>
          {busy ? (
            <>
              <Spin /> Creating…
            </>
          ) : (
            'Create'
          )}
        </button>
      </div>
      {picking && (
        <FolderPicker
          producerId={producerId}
          start={cwd ?? undefined}
          title="Folder for the new workspace"
          onClose={() => setPicking(false)}
          onPick={(p) => {
            setCwd(p);
            setPicking(false);
          }}
        />
      )}
    </form>
  );
}

/** A workspace row's "⋯" menu, listed inline under the row (the drawer's scrolling never clips it). */
export function WorkspaceMenu({
  wsName,
  active,
  onRename,
  onFolder,
  onActivate,
  onCloseWs,
  onDismiss,
}: {
  wsName: string;
  active: boolean;
  onRename: () => void;
  onFolder: () => void;
  onActivate: () => void;
  onCloseWs: () => void;
  onDismiss: () => void;
}) {
  const ref = useRef<HTMLDivElement>(null);
  const [armed, setArmed] = useState(false);
  useEffect(() => {
    ref.current?.querySelector('button')?.focus({ preventScroll: true });
  }, []);
  useEffect(() => {
    if (!armed) return;
    const t = setTimeout(() => setArmed(false), 4000);
    return () => clearTimeout(t);
  }, [armed]);
  return (
    <div
      ref={ref}
      className="t-launch"
      role="menu"
      aria-label={`Workspace ${wsName}`}
      onKeyDown={(e) => {
        if (e.key === 'Escape') {
          e.stopPropagation();
          onDismiss();
        }
      }}
    >
      <div className="t-launch-head">
        <span>Workspace</span>
        <button type="button" className="t-launch-x" onClick={onDismiss} aria-label="Close menu">
          ✕
        </button>
      </div>
      <button type="button" role="menuitem" className="t-launch-item" onClick={onRename}>
        Rename
      </button>
      <button type="button" role="menuitem" className="t-launch-item" onClick={onFolder}>
        Set folder…
      </button>
      {!active && (
        <button type="button" role="menuitem" className="t-launch-item" onClick={onActivate} title="Show this workspace in the window">
          Make active
        </button>
      )}
      <button
        type="button"
        role="menuitem"
        className={`t-launch-item ws-close${armed ? ' armed' : ''}`}
        title="Close this workspace in SplitGrid Lite: its terminals and the agents in them end"
        onClick={() => {
          if (!armed) return setArmed(true);
          setArmed(false);
          onCloseWs();
        }}
      >
        {armed ? 'Tap again to close: its terminals end' : 'Close workspace'}
      </button>
    </div>
  );
}

/** The inline rename field that takes the workspace name's place in its row. */
export function RenameField({ initial, busy, onSave, onCancel }: { initial: string; busy: boolean; onSave: (name: string) => void; onCancel: () => void }) {
  const [v, setV] = useState(initial);
  const ref = useRef<HTMLInputElement>(null);
  useEffect(() => {
    ref.current?.focus();
    ref.current?.select();
  }, []);
  const ok = v.trim().length > 0 && v.trim() !== initial;
  return (
    <form
      className="ws-rename"
      onSubmit={(e) => {
        e.preventDefault();
        if (ok && !busy) onSave(v.trim());
      }}
    >
      <input
        ref={ref}
        className="ws-input"
        value={v}
        onChange={(e) => setV(e.target.value)}
        maxLength={MAX_WS_NAME}
        aria-label="Workspace name"
        onKeyDown={(e) => {
          if (e.key === 'Escape') {
            e.stopPropagation();
            onCancel();
          }
        }}
      />
      <button type="submit" className="ws-btn primary" disabled={!ok || busy}>
        {busy ? <Spin /> : 'Save'}
      </button>
      <button type="button" className="ws-btn" onClick={onCancel}>
        Cancel
      </button>
    </form>
  );
}

const pendingWord: Record<WsCmdBody['action'], string> = {
  wsCreate: 'Creating…',
  wsRename: 'Renaming…',
  wsFolder: 'Setting the folder…',
  wsClose: 'Closing…',
  wsActivate: 'Switching…',
  listDir: 'Listing…',
};
const failWord: Record<WsCmdBody['action'], string> = {
  wsCreate: "Couldn't create the workspace",
  wsRename: "Couldn't rename",
  wsFolder: "Couldn't set the folder",
  wsClose: "Couldn't close the workspace",
  wsActivate: "Couldn't switch to it",
  listDir: "Couldn't list the folder",
};

/** The last workspace command's progress or error, under its row. Success shows as the tree changing. */
export function WsCmdLine({ st, onDismiss }: { st: Tracked | null; onDismiss: () => void }) {
  if (!st || st.state === 'ok') return null;
  if (st.state === 'error') {
    return (
      <div className="t-spawn t-spawn-err" role="alert">
        <span>
          {failWord[st.action]}: {cmdErrorText(st.error)}
        </span>
        <button type="button" className="t-launch-x" onClick={onDismiss} aria-label="Dismiss">
          ✕
        </button>
      </div>
    );
  }
  return (
    <div className="t-spawn" role="status">
      <Spin />
      {pendingWord[st.action]}
    </div>
  );
}
