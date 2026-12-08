'use client';

import { useEffect, useRef, useState } from 'react';
import { cmdErrorText } from '@/lib/answer';
import type { Launcher, Session } from '@/lib/protocol';
import { runningTasks, taskSummary } from '@/lib/tasks';
import { splitSubs, type DeviceNode, type EnvNode, type PaneNode, type WorkspaceNode } from '@/lib/viewstore';
import { agentLabel, relTime, StateDot, TaskIcon } from './bits';

export interface Selection {
  producerId: string;
  sessionId: string;
}

/** A "New agent" request of one workspace, as the tree shows it. */
export type SpawnView = { launcher: string; status: 'sending' | 'starting' | 'error'; error?: string };
export const spawnKey = (producerId: string, workspaceId: string) => `${producerId}\n${workspaceId}`;

export interface SpawnProps {
  spawns: Record<string, SpawnView>;
  onSpawn: (producerId: string, workspaceId: string, launcher: string) => void;
  onDismissSpawn: (key: string) => void;
}

function Waiting({ n }: { n: number }) {
  if (!n) return null;
  return (
    <span className="count-waiting" title={`${n} waiting for you`}>
      {n}
    </span>
  );
}

/** Running subagents / shells of a session, as a small count. */
function RunningTasks({ s }: { s: Session }) {
  const running = runningTasks(s);
  if (!running.length) return null;
  const kind = running.every((t) => t.kind === 'shell') ? 'shell' : 'subagent';
  const label = taskSummary(s) ?? '';
  return (
    <span className="t-tasks" title={label} aria-label={label}>
      <TaskIcon kind={kind} />
      {running.length}
    </span>
  );
}

type RowProps = { producerId: string; sel: Selection | null; onSelect: (s: Selection) => void; now: number };

const isSel = (sel: Selection | null, producerId: string, id: string) => sel?.producerId === producerId && sel.sessionId === id;

function SessionRow({ s, producerId, sel, onSelect, now, sub }: RowProps & { s: Session; sub?: boolean }) {
  const active = isSel(sel, producerId, s.id);
  return (
    <button
      type="button"
      className={`t-session${sub ? ' t-sub' : ''}${active ? ' active' : ''}${s.state === 'ended' ? ' ended' : ''}`}
      onClick={() => onSelect({ producerId, sessionId: s.id })}
      aria-current={active ? 'true' : undefined}
      title={sub ? `Subagent: ${s.title ?? ''}` : undefined}
    >
      <StateDot state={s.state} />
      {sub && (
        <span className="t-sub-mark" aria-label="subagent">
          <TaskIcon kind="subagent" />
        </span>
      )}
      <span className="t-title">{s.title || (sub ? 'Subagent' : `${agentLabel(s.agent)} session`)}</span>
      <RunningTasks s={s} />
      <span className="t-meta">{relTime(s.updatedAt, now)}</span>
    </button>
  );
}

/** A parent's subagent sessions: the running ones, then the finished ones folded behind a toggle. */
function SubList({ parent, subs, ...row }: RowProps & { parent: Session; subs: Session[] }) {
  const [showFinished, setShowFinished] = useState(false);
  const { running, finished } = splitSubs(subs, parent);
  const finishedHasSel = finished.some((x) => isSel(row.sel, row.producerId, x.id));
  const open = showFinished || finishedHasSel;
  return (
    <div className="t-subs">
      {running.map((x) => (
        <SessionRow key={x.id} s={x} sub {...row} />
      ))}
      {finished.length > 0 && (
        <>
          {open && finished.map((x) => <SessionRow key={x.id} s={x} sub {...row} />)}
          <button type="button" className="t-older t-sub-fold" onClick={() => setShowFinished(!open)} disabled={finishedHasSel && open} aria-expanded={open}>
            {open ? 'Hide finished' : `${finished.length} finished ${finished.length === 1 ? 'subagent' : 'subagents'}`}
          </button>
        </>
      )}
    </div>
  );
}

/** A session row with its subagent sessions under it. */
function SessionBlock({ s, subs, ...row }: RowProps & { s: Session; subs: Session[] | undefined }) {
  return (
    <>
      <SessionRow s={s} {...row} />
      {subs && subs.length > 0 && <SubList parent={s} subs={subs} {...row} />}
    </>
  );
}

function PaneGroup({ pane, producerId, sel, onSelect, now }: { pane: PaneNode; producerId: string; sel: Selection | null; onSelect: (s: Selection) => void; now: number }) {
  const [showOlder, setShowOlder] = useState(false);
  const [first, ...older] = pane.sessions;
  // Also open when a subagent session of an older session is selected.
  const olderHasSel = older.some((s) => isSel(sel, producerId, s.id) || (pane.subs[s.id] ?? []).some((x) => isSel(sel, producerId, x.id)));
  const open = showOlder || olderHasSel;
  const row = { producerId, sel, onSelect, now };
  return (
    <div className="t-pane">
      <div className="t-pane-head">
        <span className="t-pane-title">{pane.title || 'Pane'}</span>
        <Waiting n={pane.waiting} />
      </div>
      <SessionBlock s={first} subs={pane.subs[first.id]} {...row} />
      {older.length > 0 && (
        <>
          {open && older.map((s) => <SessionBlock key={s.id} s={s} subs={pane.subs[s.id]} {...row} />)}
          <button type="button" className="t-older" onClick={() => setShowOlder(!open)} disabled={olderHasSel && open}>
            {open ? 'Hide older' : `${older.length} older`}
          </button>
        </>
      )}
    </div>
  );
}

/** The "+" of a workspace row: picks one of the window's launchers. Listed inline under the row, so the drawer's
 *  scrolling never clips it. */
function LaunchMenu({ launchers, wsName, onPick, onClose }: { launchers: Launcher[]; wsName: string; onPick: (cmd: string) => void; onClose: () => void }) {
  const ref = useRef<HTMLDivElement>(null);
  useEffect(() => {
    ref.current?.querySelector('button')?.focus({ preventScroll: true });
  }, []);
  return (
    <div
      ref={ref}
      className="t-launch"
      role="menu"
      aria-label={`New agent in ${wsName}`}
      onKeyDown={(e) => {
        if (e.key === 'Escape') {
          e.stopPropagation();
          onClose();
        }
      }}
    >
      <div className="t-launch-head">
        <span>New agent</span>
        <button type="button" className="t-launch-x" onClick={onClose} aria-label="Close">
          ✕
        </button>
      </div>
      {launchers.map((l) => (
        <button key={l.cmd} type="button" role="menuitem" className="t-launch-item" onClick={() => onPick(l.cmd)}>
          <span className="mono">{l.cmd}</span>
          {l.agent && <span className="t-launch-agent">· {l.agent}</span>}
        </button>
      ))}
    </div>
  );
}

function SpawnLine({ v, onDismiss }: { v: SpawnView; onDismiss: () => void }) {
  if (v.status === 'error') {
    return (
      <div className="t-spawn t-spawn-err" role="alert">
        <span>
          Couldn&apos;t start {v.launcher}: {cmdErrorText(v.error)}
        </span>
        <button type="button" className="t-launch-x" onClick={onDismiss} aria-label="Dismiss">
          ✕
        </button>
      </div>
    );
  }
  return (
    <div className="t-spawn" role="status">
      <span className="t-spawn-spin" aria-hidden="true" />
      {v.status === 'sending' ? `Sending ${v.launcher}…` : `Starting ${v.launcher}…`}
    </div>
  );
}

function WorkspaceGroup({ w, producerId, launchers, sel, onSelect, now, spawns, onSpawn, onDismissSpawn }: RowProps & SpawnProps & { w: WorkspaceNode; launchers: Launcher[] }) {
  const [menu, setMenu] = useState(false);
  const key = spawnKey(producerId, w.id);
  const spawn = spawns[key];
  const canSpawn = w.real && launchers.length > 0;
  // A workspace without agent sessions is listed only to start one there.
  if (!w.panes.length && !canSpawn && !spawn) return null;
  return (
    <div className="t-ws">
      <div className="t-ws-head">
        <span>{w.name || 'Workspace'}</span>
        <Waiting n={w.waiting} />
        {canSpawn && (
          <button
            type="button"
            className="t-ws-add"
            onClick={() => setMenu(!menu)}
            aria-expanded={menu}
            aria-haspopup="menu"
            aria-label={`New agent in ${w.name || 'workspace'}`}
            title="New agent"
          >
            <svg viewBox="0 0 16 16" width="12" height="12" aria-hidden="true">
              <path d="M8 3v10M3 8h10" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" />
            </svg>
          </button>
        )}
      </div>
      {canSpawn && menu && (
        <LaunchMenu
          launchers={launchers}
          wsName={w.name || 'workspace'}
          onClose={() => setMenu(false)}
          onPick={(cmd) => {
            setMenu(false);
            onSpawn(producerId, w.id, cmd);
          }}
        />
      )}
      {spawn && <SpawnLine v={spawn} onDismiss={() => onDismissSpawn(key)} />}
      {w.panes.map((pane) => (
        <PaneGroup key={pane.id} pane={pane} producerId={producerId} sel={sel} onSelect={onSelect} now={now} />
      ))}
    </div>
  );
}

function EnvGroup({ env, sel, onSelect, now, ...spawn }: SpawnProps & { env: EnvNode; sel: Selection | null; onSelect: (s: Selection) => void; now: number }) {
  const p = env.producer;
  // Starting an agent needs a live window with control on and something to start.
  const launchers = p.online && p.control ? (p.launchers ?? []) : [];
  const anySessions = env.workspaces.some((w) => w.panes.length > 0);
  return (
    <div className={`t-env${p.online ? '' : ' offline'}`}>
      <div className="t-env-head" title={p.online ? undefined : 'This window is offline; showing its last known state'}>
        <span className="t-env-name">{p.envName || 'Window'}</span>
        {!p.online && <span className="tag">offline</span>}
        {p.online && !p.control && (
          <span className="tag" title="Control is off in this window: view only">
            view only
          </span>
        )}
        <Waiting n={env.waiting} />
      </div>
      {!anySessions && <div className="t-empty">No agent sessions</div>}
      {env.workspaces.map((w) => (
        <WorkspaceGroup key={w.id} w={w} producerId={p.producerId} launchers={launchers} sel={sel} onSelect={onSelect} now={now} {...spawn} />
      ))}
    </div>
  );
}

export function Tree({ devices, sel, onSelect, now, ...spawn }: SpawnProps & { devices: DeviceNode[]; sel: Selection | null; onSelect: (s: Selection) => void; now: number }) {
  if (devices.length === 0) {
    return (
      <div className="t-none">
        <p>No windows connected.</p>
        <p className="hint">Turn on Remote in a SplitGrid Lite window and sign in with the same account.</p>
      </div>
    );
  }
  return (
    <nav className="tree" aria-label="Sessions">
      {devices.map((d) => (
        <section key={d.deviceId} className={`t-device${d.online ? '' : ' offline'}`}>
          <div className="t-device-head">
            <svg viewBox="0 0 16 16" width="13" height="13" aria-hidden="true">
              <rect x="2" y="3" width="12" height="8" rx="1.2" fill="none" stroke="currentColor" strokeWidth="1.3" />
              <path d="M1 13h14" stroke="currentColor" strokeWidth="1.3" strokeLinecap="round" />
            </svg>
            <span className="t-device-name">{d.deviceName || 'Mac'}</span>
            <Waiting n={d.waiting} />
          </div>
          {d.envs.map((e) => (
            <EnvGroup key={e.producer.producerId} env={e} sel={sel} onSelect={onSelect} now={now} {...spawn} />
          ))}
        </section>
      ))}
    </nav>
  );
}
