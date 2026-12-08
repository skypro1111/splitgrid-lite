'use client';

import { useEffect, useRef, useState } from 'react';
import { cmdErrorText } from '@/lib/answer';
import type { Launcher, Session } from '@/lib/protocol';
import { runningTasks, taskSummary } from '@/lib/tasks';
import { splitSubs, type DeviceNode, type EnvNode, type PaneNode, type WorkspaceNode } from '@/lib/viewstore';
import { agentLabel, relTime, StateDot, TaskIcon } from './bits';
import { FolderPicker, NewWorkspaceForm, RenameField, useWsCmd, WorkspaceMenu, WsCmdLine } from './Workspaces';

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

/** Workspace management needs a live window with control on (PROTOCOL.md "Workspace management"). */
type WsProps = { manage: boolean };

function WorkspaceGroup({ w, producerId, launchers, sel, onSelect, now, spawns, onSpawn, onDismissSpawn, manage }: RowProps & SpawnProps & WsProps & { w: WorkspaceNode; launchers: Launcher[] }) {
  const [menu, setMenu] = useState<'launch' | 'ws' | null>(null);
  const [renaming, setRenaming] = useState(false);
  const [picking, setPicking] = useState(false);
  const ws = useWsCmd(producerId);
  const key = spawnKey(producerId, w.id);
  const spawn = spawns[key];
  const canSpawn = w.real && launchers.length > 0;
  const canManage = w.real && manage;
  const renameBusy = ws.st?.action === 'wsRename' && ws.st.state === 'pending';
  // A rename ends when the window took it (the tree shows the new name); an error keeps the field for another try.
  const renameOk = ws.st?.action === 'wsRename' && ws.st.state === 'ok';
  useEffect(() => {
    if (renameOk) setRenaming(false);
  }, [renameOk]);
  // Control turned off or the window went offline: drop what was open.
  useEffect(() => {
    if (canManage) return;
    setRenaming(false);
    setPicking(false);
    setMenu((m) => (m === 'ws' ? null : m));
  }, [canManage]);
  // A workspace without agent sessions is listed only where it can be managed or an agent started in it.
  if (!w.panes.length && !canSpawn && !canManage && !spawn) return null;
  const label = w.name || 'Workspace';
  const pick = (f: () => void) => () => {
    setMenu(null);
    f();
  };
  return (
    <div className={`t-ws${w.active ? ' is-active' : ''}`}>
      <div className="t-ws-head">
        {renaming && canManage ? (
          <RenameField
            initial={w.name}
            busy={renameBusy}
            onCancel={() => {
              setRenaming(false);
              ws.reset();
            }}
            onSave={(name) => ws.run({ action: 'wsRename', workspaceId: w.id, name })}
          />
        ) : (
          <>
            <span className="t-ws-name" title={w.active ? `${label} (active in the window)` : label}>
              {w.active && <span className="t-ws-active" aria-label="active in the window" />}
              {label}
            </span>
            <Waiting n={w.waiting} />
            {canManage && (
              <button
                type="button"
                className="t-ws-add t-ws-more"
                onClick={() => setMenu(menu === 'ws' ? null : 'ws')}
                aria-expanded={menu === 'ws'}
                aria-haspopup="menu"
                aria-label={`Workspace actions for ${label}`}
                title="Workspace actions"
              >
                <svg viewBox="0 0 16 16" width="12" height="12" aria-hidden="true">
                  <circle cx="3.5" cy="8" r="1.3" fill="currentColor" />
                  <circle cx="8" cy="8" r="1.3" fill="currentColor" />
                  <circle cx="12.5" cy="8" r="1.3" fill="currentColor" />
                </svg>
              </button>
            )}
            {canSpawn && (
              <button
                type="button"
                className="t-ws-add"
                onClick={() => setMenu(menu === 'launch' ? null : 'launch')}
                aria-expanded={menu === 'launch'}
                aria-haspopup="menu"
                aria-label={`New agent in ${label}`}
                title="New agent"
              >
                <svg viewBox="0 0 16 16" width="12" height="12" aria-hidden="true">
                  <path d="M8 3v10M3 8h10" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" />
                </svg>
              </button>
            )}
          </>
        )}
      </div>
      {w.cwd && !renaming && (
        <div className="t-ws-cwd mono" title={w.cwd}>
          <bdi>{w.cwd}</bdi>
        </div>
      )}
      {canManage && menu === 'ws' && (
        <WorkspaceMenu
          wsName={label}
          active={!!w.active}
          onDismiss={() => setMenu(null)}
          onRename={pick(() => {
            ws.reset();
            setRenaming(true);
          })}
          onFolder={pick(() => setPicking(true))}
          onActivate={pick(() => ws.run({ action: 'wsActivate', workspaceId: w.id }))}
          onCloseWs={pick(() => ws.run({ action: 'wsClose', workspaceId: w.id }))}
        />
      )}
      {canSpawn && menu === 'launch' && (
        <LaunchMenu
          launchers={launchers}
          wsName={label}
          onClose={() => setMenu(null)}
          onPick={(cmd) => {
            setMenu(null);
            onSpawn(producerId, w.id, cmd);
          }}
        />
      )}
      <WsCmdLine st={ws.st} onDismiss={ws.reset} />
      {canManage && picking && (
        <FolderPicker
          producerId={producerId}
          start={w.cwd}
          title={`Folder for ${label}`}
          onClose={() => setPicking(false)}
          onPick={(cwd) => {
            setPicking(false);
            ws.run({ action: 'wsFolder', workspaceId: w.id, cwd });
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
  const manage = p.online && p.control;
  // Starting an agent needs a live window with control on and something to start.
  const launchers = manage ? (p.launchers ?? []) : [];
  const anySessions = env.workspaces.some((w) => w.panes.length > 0);
  const [creating, setCreating] = useState(false);
  useEffect(() => {
    if (!manage) setCreating(false);
  }, [manage]);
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
        {manage && (
          <button type="button" className="t-env-add" onClick={() => setCreating(!creating)} aria-expanded={creating} title="New workspace in this window">
            + Workspace
          </button>
        )}
      </div>
      {manage && creating && <NewWorkspaceForm producerId={p.producerId} onClose={() => setCreating(false)} />}
      {!anySessions && <div className="t-empty">No agent sessions</div>}
      {env.workspaces.map((w) => (
        <WorkspaceGroup key={w.id} w={w} producerId={p.producerId} launchers={launchers} manage={manage} sel={sel} onSelect={onSelect} now={now} {...spawn} />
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
