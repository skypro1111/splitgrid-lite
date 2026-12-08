'use client';

import { useCallback, useEffect, useReducer, useRef } from 'react';
import type { ToViewer, ViewerMsg } from '@/lib/protocol';
import { initialView, viewReducer } from '@/lib/viewstore';

/** Connects to /ws/viewer, keeps the view state, reconnects with backoff (refreshing the session cookie first). */
export function useRelay() {
  const [state, dispatch] = useReducer(viewReducer, initialView);
  const wsRef = useRef<WebSocket | null>(null);

  const send = useCallback((m: ViewerMsg) => {
    const ws = wsRef.current;
    if (!ws || ws.readyState !== WebSocket.OPEN) return false;
    ws.send(JSON.stringify(m));
    return true;
  }, []);

  useEffect(() => {
    let stopped = false;
    let attempt = 0;
    let timer: ReturnType<typeof setTimeout> | undefined;

    let retrying = false;
    const connect = () => {
      if (stopped || wsRef.current) return;
      const url = `${location.protocol === 'https:' ? 'wss' : 'ws'}://${location.host}/ws/viewer`;
      const ws = new WebSocket(url);
      wsRef.current = ws;
      let opened = false;
      ws.onopen = () => {
        opened = true;
        attempt = 0;
        dispatch({ type: 'status', status: 'open' });
      };
      ws.onmessage = (ev) => {
        if (typeof ev.data !== 'string') return;
        let msg: ToViewer;
        try {
          msg = JSON.parse(ev.data) as ToViewer;
        } catch {
          return;
        }
        dispatch({ type: 'msg', msg });
      };
      ws.onclose = () => {
        if (wsRef.current === ws) wsRef.current = null;
        if (stopped) return;
        dispatch({ type: 'status', status: 'reconnecting' });
        void retry(!opened);
      };
    };

    // A refused upgrade shows up as a plain close; ask the page side whether the session is still good. That request
    // goes through proxy.ts, which refreshes an expiring cookie, so the next attempt carries a fresh token.
    const retry = async (refused: boolean) => {
      retrying = true;
      attempt++;
      if (refused || attempt > 1) {
        try {
          const r = await fetch('/api/session', { cache: 'no-store', credentials: 'same-origin' });
          if (r.status === 401) {
            retrying = false;
            dispatch({ type: 'status', status: 'signedOut' });
            return;
          }
        } catch {
          /* offline: just back off */
        }
      }
      const delay = Math.min(15_000, 500 * 2 ** Math.min(attempt, 5)) * (0.75 + Math.random() * 0.5);
      retrying = false;
      if (stopped || wsRef.current) return;
      timer = setTimeout(connect, delay);
    };

    connect();
    const onVisible = () => {
      // Phones freeze background tabs; reconnect right away when the page comes back.
      if (document.visibilityState === 'visible' && !wsRef.current && !stopped && !retrying) {
        clearTimeout(timer);
        attempt = 0;
        connect();
      }
    };
    document.addEventListener('visibilitychange', onVisible);
    return () => {
      stopped = true;
      clearTimeout(timer);
      document.removeEventListener('visibilitychange', onVisible);
      wsRef.current?.close();
      wsRef.current = null;
    };
  }, [send]);

  return { state, dispatch, send };
}
