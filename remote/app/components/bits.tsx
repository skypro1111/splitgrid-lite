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

export function clock(ms: number): string {
  return new Date(ms).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });
}
