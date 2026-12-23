'use client';

const AGENTS: Record<string, string> = { claude: 'Claude Code', antigravity: 'Antigravity', codex: 'Codex' };
export const agentLabel = (a: string) => AGENTS[a] ?? (a ? a[0].toUpperCase() + a.slice(1) : 'Agent');

const STATES = new Set(['working', 'waiting', 'done', 'ready', 'ended']);
const stateClass = (s: string) => (STATES.has(s) ? s : 'unknown');

export function StateDot({ state }: { state: string }) {
  return <span className={`dot st-${stateClass(state)}`} title={state} aria-label={state} />;
}

export function StateBadge({ state }: { state: string }) {
  return <span className={`badge st-${stateClass(state)}`}>{state}</span>;
}

export function relTime(ms: number, now: number): string {
  const d = Math.max(0, Math.round((now - ms) / 1000));
  if (d < 45) return 'now';
  if (d < 3600) return `${Math.round(d / 60)}m`;
  if (d < 86400) return `${Math.round(d / 3600)}h`;
  return `${Math.round(d / 86400)}d`;
}

const CLOCK_FMT = new Intl.DateTimeFormat(undefined, { hour: '2-digit', minute: '2-digit' });

export function clock(ms: number): string {
  return CLOCK_FMT.format(ms);
}

/** A subagent (a small bot) or a shell (a prompt) icon. */
export function TaskIcon({ kind }: { kind: string }) {
  if (kind === 'subagent') {
    return (
      <svg className="task-icon" viewBox="0 0 16 16" width="12" height="12" aria-hidden="true">
        <rect x="2.5" y="5" width="11" height="8" rx="2" fill="none" stroke="currentColor" strokeWidth="1.3" />
        <path d="M8 5V2.5M6 9h.01M10 9h.01" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" />
      </svg>
    );
  }
  return (
    <svg className="task-icon" viewBox="0 0 16 16" width="12" height="12" aria-hidden="true">
      <path d="M3 4.5 6.5 8 3 11.5M8 12h5" fill="none" stroke="currentColor" strokeWidth="1.4" strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  );
}
