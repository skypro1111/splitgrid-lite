'use client';

import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import type { Answer } from '@/lib/protocol';
import { buildTree, itemKey } from '@/lib/viewstore';
import { signOutAction } from '../actions';
import { StateBadge } from './bits';
import { Chat } from './Chat';
import { Tree, type Selection } from './Tree';
import { useRelay } from './useRelay';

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
  | { action: 'answer'; key: string; answers: Answer[] };

let cmdSeq = 0;
const newCmdId = () => `c${Date.now().toString(36)}${(cmdSeq++).toString(36)}`;

export function RemoteApp({ userLabel, devMode }: { userLabel: string; devMode: boolean }) {
  const [sel, setSel] = useState<Selection | null>(null);
  const selRef = useRef<Selection | null>(null);
  const [drawer, setDrawer] = useState(false);
  const [now, setNow] = useState(() => Date.now());
  const lastCmdBySession = useRef<Record<string, string>>({});

  const { state, dispatch, send } = useRelay();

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
    const ok = send({ t: 'cmd', id, producerId: sel.producerId, sessionId: sel.sessionId, ...cmd });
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
          <Tree devices={devices} sel={sel} onSelect={select} now={now} />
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
