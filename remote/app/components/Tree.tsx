'use client';

import { useState } from 'react';
import type { Session } from '@/lib/protocol';
import { runningTasks, taskSummary } from '@/lib/tasks';
import { splitSubs, type DeviceNode, type EnvNode, type PaneNode } from '@/lib/viewstore';
import { agentLabel, relTime, StateDot, TaskIcon } from './bits';

export interface Selection {
  producerId: string;
  sessionId: string;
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

function EnvGroup({ env, sel, onSelect, now }: { env: EnvNode; sel: Selection | null; onSelect: (s: Selection) => void; now: number }) {
  const p = env.producer;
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
      {env.workspaces.length === 0 && <div className="t-empty">No agent sessions</div>}
      {env.workspaces.map((w) => (
        <div key={w.id} className="t-ws">
          <div className="t-ws-head">
            <span>{w.name || 'Workspace'}</span>
            <Waiting n={w.waiting} />
          </div>
          {w.panes.map((pane) => (
            <PaneGroup key={pane.id} pane={pane} producerId={p.producerId} sel={sel} onSelect={onSelect} now={now} />
          ))}
        </div>
      ))}
    </div>
  );
}

export function Tree({ devices, sel, onSelect, now }: { devices: DeviceNode[]; sel: Selection | null; onSelect: (s: Selection) => void; now: number }) {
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
            <EnvGroup key={e.producer.producerId} env={e} sel={sel} onSelect={onSelect} now={now} />
          ))}
        </section>
      ))}
    </nav>
  );
}
