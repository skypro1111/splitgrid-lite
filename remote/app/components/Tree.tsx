'use client';

import { useState } from 'react';
import type { Session } from '@/lib/protocol';
import { runningTasks, taskSummary } from '@/lib/tasks';
import type { DeviceNode, EnvNode, PaneNode } from '@/lib/viewstore';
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

function SessionRow({ s, producerId, sel, onSelect, now }: { s: Session; producerId: string; sel: Selection | null; onSelect: (s: Selection) => void; now: number }) {
  const active = sel?.producerId === producerId && sel.sessionId === s.id;
  return (
    <button
      type="button"
      className={`t-session${active ? ' active' : ''}${s.state === 'ended' ? ' ended' : ''}`}
      onClick={() => onSelect({ producerId, sessionId: s.id })}
      aria-current={active ? 'true' : undefined}
    >
      <StateDot state={s.state} />
      <span className="t-title">{s.title || `${agentLabel(s.agent)} session`}</span>
      <RunningTasks s={s} />
      <span className="t-meta">{relTime(s.updatedAt, now)}</span>
    </button>
  );
}

function PaneGroup({ pane, producerId, sel, onSelect, now }: { pane: PaneNode; producerId: string; sel: Selection | null; onSelect: (s: Selection) => void; now: number }) {
  const [showOlder, setShowOlder] = useState(false);
  const [first, ...older] = pane.sessions;
  const olderHasSel = older.some((s) => sel?.producerId === producerId && sel.sessionId === s.id);
  const open = showOlder || olderHasSel;
  return (
    <div className="t-pane">
      <div className="t-pane-head">
        <span className="t-pane-title">{pane.title || 'Pane'}</span>
        <Waiting n={pane.waiting} />
      </div>
      <SessionRow s={first} producerId={producerId} sel={sel} onSelect={onSelect} now={now} />
      {older.length > 0 && (
        <>
          {open && older.map((s) => <SessionRow key={s.id} s={s} producerId={producerId} sel={sel} onSelect={onSelect} now={now} />)}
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
