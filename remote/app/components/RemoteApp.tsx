'use client';

import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import type { Answer } from '@/lib/protocol';
import { buildTree, itemKey } from '@/lib/viewstore';
import { signOutAction } from '../actions';
import { StateBadge } from './bits';
import { Chat } from './Chat';
import { spawnKey, Tree, type Selection, type SpawnView } from './Tree';
import { useRelay } from './useRelay';
import { WsCmdContext, type WsCmdApi, type WsCmdBody } from './Workspaces';

function readHash(): Selection | null {
  const m = location.hash.match(/^#s=([^&]+)&([^&]+)$/);
  if (!m) return null;
  try {
    return { producerId: decodeURIComponent(m[1]), sessionId: decodeURIComponent(m[2]) };
  } catch {
    return null;
  }
}

function writeHash(sel: Selection | null) {
  const h = sel ? `#s=${encodeURIComponent(sel.producerId)}&${encodeURIComponent(sel.sessionId)}` : '';
  if (location.hash !== h) history.replaceState(null, '', h || location.pathname + location.search);
}

type CmdBody =
  | { action: 'prompt'; text: string }
  | { action: 'interrupt' }
  | { action: 'permission'; key: string; option: number }
  | { action: 'answer'; key: string; answers: Answer[] }
  | { action: 'close'; paneId: string };

/** A "New agent" sent from a workspace row. `known`: the workspace's sessions at the time, so the hint ends when a
 *  new one shows up there (its agent's first hook), or after SPAWN_HINT_MS. */
type Spawn = { producerId: string; workspaceId: string; launcher: string; cmdId: string | null; at: number; known: string[] };
const SPAWN_HINT_MS = 60_000;

let cmdSeq = 0;
const newCmdId = () => `c${Date.now().toString(36)}${(cmdSeq++).toString(36)}`;

export function RemoteApp({ userLabel, devMode }: { userLabel: string; devMode: boolean }) {
  const [sel, setSel] = useState<Selection | null>(null);
  const selRef = useRef<Selection | null>(null);
  const [drawer, setDrawer] = useState(false);
  const [now, setNow] = useState(() => Date.now());
  const lastCmdBySession = useRef<Record<string, string>>({});
  const [spawns, setSpawns] = useState<Record<string, Spawn>>({});

  const { state, dispatch, send } = useRelay();

  const startSpawn = useCallback(
    (producerId: string, workspaceId: string, launcher: string) => {
      const id = newCmdId();
      // Never tied to a session: the relay forwards it with an empty sessionId.
      const ok = send({ t: 'cmd', id, producerId, sessionId: '', action: 'spawn', workspaceId, launcher });
      if (ok) dispatch({ type: 'cmdSent', id, action: 'spawn', at: Date.now() });
      const known = (state.producers[producerId]?.sessions ?? []).filter((x) => x.workspaceId === workspaceId && x.parentId === undefined).map((x) => x.id);
      setSpawns((prev) => ({ ...prev, [spawnKey(producerId, workspaceId)]: { producerId, workspaceId, launcher, cmdId: ok ? id : null, at: Date.now(), known } }));
    },
    [send, dispatch, state.producers],
  );
  const dismissSpawn = useCallback((k: string) => setSpawns(({ [k]: _, ...rest }) => rest), []);

  // Workspace management and folder listing (never tied to a session: the relay forwards them with an empty
  // sessionId). `epoch` counts socket opens, so a command lost with a dropped socket ends as an error.
  const [epoch, setEpoch] = useState(0);
  useEffect(() => {
    if (state.status === 'open') setEpoch((n) => n + 1);
  }, [state.status]);
  const sendWs = useCallback(
    (producerId: string, body: WsCmdBody) => {
      const id = newCmdId();
      if (!send({ t: 'cmd', id, producerId, sessionId: '', ...body })) return null;
      dispatch({ type: 'cmdSent', id, action: body.action, at: Date.now() });
      return id;
    },
    [send, dispatch],
  );
  const wsApi = useMemo<WsCmdApi>(() => ({ send: sendWs, cmds: state.cmds, status: state.status, epoch }), [sendWs, state.cmds, state.status, epoch]);

  const spawnStatus = (sp: Spawn): SpawnView => {
    if (sp.cmdId === null) return { launcher: sp.launcher, status: 'error', error: 'not connected to the relay' };
    const c = state.cmds[sp.cmdId];
    if (c?.state === 'error') return { launcher: sp.launcher, status: 'error', error: c.error };
    return { launcher: sp.launcher, status: c?.state === 'ok' ? 'starting' : 'sending' };
  };
  // A hint ends when a new session shows up in its workspace, or after a minute; an error stays until dismissed.
  useEffect(() => {
    const now = Date.now();
    let next = Infinity;
    const done: string[] = [];
    for (const [k, sp] of Object.entries(spawns)) {
      if (spawnStatus(sp).status === 'error') continue;
      const appeared = (state.producers[sp.producerId]?.sessions ?? []).find((x) => x.workspaceId === sp.workspaceId && x.parentId === undefined && !sp.known.includes(x.id));
      // The agent started from here: open its session (the window's own sessions list is newest first).
      if (appeared && spawnStatus(sp).status === 'starting') follow({ producerId: sp.producerId, sessionId: appeared.id });
      if (appeared || now - sp.at >= SPAWN_HINT_MS) done.push(k);
      else next = Math.min(next, sp.at + SPAWN_HINT_MS - now);
    }
    if (done.length) {
      setSpawns((prev) => Object.fromEntries(Object.entries(prev).filter(([k]) => !done.includes(k))));
      return;
    }
    if (next === Infinity) return;
    const t = setTimeout(() => setSpawns((prev) => ({ ...prev })), next + 50);
    return () => clearTimeout(t);
  }, [spawns, state.producers, state.cmds]);
  const spawnViews = useMemo(() => Object.fromEntries(Object.entries(spawns).map(([k, sp]) => [k, spawnStatus(sp)])), [spawns, state.cmds]);

  useEffect(() => {
    const s = readHash();
    selRef.current = s;
    setSel(s);
    if (!s) setDrawer(true);
    const t = setInterval(() => setNow(Date.now()), 30_000);
    return () => clearInterval(t);
  }, []);

  const select = useCallback((s: Selection) => {
    selRef.current = s;
    setSel(s);
    writeHash(s);
    setDrawer(false);
  }, []);

  /** Switch to a session without closing the drawer (the user didn't pick it: the pane moved on). */
  const follow = useCallback((s: Selection) => {
    selRef.current = s;
    setSel(s);
    writeHash(s);
  }, []);

  // The selected session is its pane's current one: when the pane moves on to another session (`/resume`,
  // `/clear`, the agent restarted), follow it, so the chat stays on the pane.
  const paneRef = useRef<{ producerId: string; paneId: string; current: string } | null>(null);
  useEffect(() => {
    const s = selRef.current;
    const p = s ? state.producers[s.producerId] : undefined;
    if (!s || !p) return;
    const panes = p.workspaces.flatMap((w) => w.panes);
    const f = paneRef.current;
    if (f && f.producerId === s.producerId && f.current === s.sessionId) {
      const next = panes.find((x) => x.id === f.paneId)?.sessionIds[0];
      if (next && next !== s.sessionId && p.sessions.some((x) => x.id === next)) {
        paneRef.current = { ...f, current: next };
        follow({ producerId: s.producerId, sessionId: next });
        return;
      }
    }
    const owner = panes.find((x) => x.sessionIds.includes(s.sessionId));
    paneRef.current = owner && owner.sessionIds[0] === s.sessionId ? { producerId: s.producerId, paneId: owner.id, current: s.sessionId } : f && f.current === s.sessionId ? f : null;
  }, [state.producers, sel, follow]);

  const devices = useMemo(() => buildTree(state.producers), [state.producers]);
  const producer = sel ? state.producers[sel.producerId] : undefined;
  const session = producer?.sessions.find((x) => x.id === sel?.sessionId);
  const key = sel ? itemKey(sel.producerId, sel.sessionId) : '';
  const totalWaiting = devices.reduce((n, d) => n + d.waiting, 0);

  // Ask for the backlog when a session is picked, and again whenever its cache was invalidated (socket or window
  // reconnected). Fires once per change of these inputs, not on every session update.
  const loaded = !!state.loaded[key];
  const known = !!session;
  useEffect(() => {
    const s = selRef.current;
    if (s && known && !loaded && state.status === 'open') send({ t: 'open', producerId: s.producerId, sessionId: s.sessionId });
  }, [key, known, loaded, state.status, send]);

  useEffect(() => {
    document.title = totalWaiting ? `(${totalWaiting}) SplitGrid Remote` : 'SplitGrid Remote';
  }, [totalWaiting]);

  /** Sends a command for the selected session; returns its id, or null when the socket is not open. */
  const sendCmd = (cmd: CmdBody): string | null => {
    if (!sel) return null;
    const id = newCmdId();
    // `close` is about the pane, not the session.
    const ok = send({ t: 'cmd', id, producerId: sel.producerId, sessionId: cmd.action === 'close' ? '' : sel.sessionId, ...cmd });
    if (!ok) return null;
    dispatch({ type: 'cmdSent', id, action: cmd.action, at: Date.now() });
    lastCmdBySession.current[key] = id;
    return id;
  };
  const lastCmdId = lastCmdBySession.current[key];
  const lastCmd = lastCmdId ? state.cmds[lastCmdId] : undefined;

  const statusText = state.status === 'open' ? null : state.status === 'signedOut' ? 'Signed out' : state.status === 'connecting' ? 'Connecting…' : 'Reconnecting…';

  return (
    <div className={`shell${drawer ? ' drawer-open' : ''}`}>
      <aside className="side">
        <div className="side-head">
          <span className="brand">
            <span className="brand-mark" aria-hidden="true" />
            SplitGrid Remote
          </span>
          {devMode && <span className="tag tag-dev">dev auth</span>}
          <button type="button" className="icon-btn only-mobile" onClick={() => setDrawer(false)} aria-label="Close list">
            ✕
          </button>
        </div>
        <div className="side-body">
          <WsCmdContext.Provider value={wsApi}>
            <Tree devices={devices} sel={sel} onSelect={select} now={now} spawns={spawnViews} onSpawn={startSpawn} onDismissSpawn={dismissSpawn} />
          </WsCmdContext.Provider>
        </div>
        <div className="side-foot">
          <span className="user" title={userLabel}>
            {userLabel}
          </span>
          <form action={signOutAction}>
            <button type="submit" className="link-btn">
              Sign out
            </button>
          </form>
        </div>
      </aside>
      <div className="scrim only-mobile" onClick={() => setDrawer(false)} />

      <main className="main">
        <div className="topbar only-mobile">
          <button type="button" className="icon-btn" onClick={() => setDrawer(true)} aria-label="Sessions">
            <svg viewBox="0 0 16 16" width="18" height="18" aria-hidden="true">
              <path d="M2 4h12M2 8h12M2 12h12" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" />
            </svg>
            {totalWaiting > 0 && <span className="count-waiting">{totalWaiting}</span>}
          </button>
          <span className="topbar-title">{session ? session.title || 'Session' : 'SplitGrid Remote'}</span>
          {session && <StateBadge state={session.state} />}
        </div>
        {statusText && (
          <div className={`conn conn-${state.status}`} role="status">
            {statusText}
            {state.status === 'signedOut' && (
              <a href="/login" className="link-btn">
                Sign in
              </a>
            )}
          </div>
        )}
        {producer && session ? (
          <Chat
            key={key}
            producer={producer}
            session={session}
            items={state.items[key]}
            loaded={loaded}
            lastCmd={lastCmd}
            lastCmdId={lastCmdId}
            cmds={state.cmds}
            onPrompt={(text) => sendCmd({ action: 'prompt', text }) !== null}
            onInterrupt={() => sendCmd({ action: 'interrupt' })}
            onPermission={(pkey, option) => sendCmd({ action: 'permission', key: pkey, option })}
            onAnswer={(pkey, answers) => sendCmd({ action: 'answer', key: pkey, answers })}
            onClosePane={() => sendCmd({ action: 'close', paneId: session.paneId })}
            onOpenSession={(sessionId) => select({ producerId: producer.producerId, sessionId })}
          />
        ) : (
          <div className="placeholder">
            {sel && state.status === 'open' && Object.keys(state.producers).length > 0 ? <p>This session is no longer shown.</p> : <p>Pick a session.</p>}
            <button type="button" className="btn only-mobile" onClick={() => setDrawer(true)}>
              Show sessions
            </button>
          </div>
        )}
      </main>
    </div>
  );
}
