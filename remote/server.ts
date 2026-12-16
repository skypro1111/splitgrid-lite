// SplitGrid Remote: one Node process serving the Next.js UI and both WebSockets (/ws/producer, /ws/viewer).
import { readFileSync } from 'node:fs';
import { createServer, type IncomingMessage, type ServerResponse } from 'node:http';
import { join } from 'node:path';
import type { Duplex } from 'node:stream';
import nextEnv from '@next/env';
import next from 'next';
import { WebSocketServer, type WebSocket } from 'ws';
import { AuthError, authenticateProducer, authenticateViewer, createWorkosVerifier, type AuthDeps } from './lib/auth';
import { loadServerConfig } from './lib/config';
import { MAX_FRAME_BYTES } from './lib/protocol';
import { alertText, sessionLink } from './lib/alerts';
import { barkInfo, parseBarkConfig, PushStore, Pusher } from './lib/push';
import { CLOSE, Relay } from './lib/relay';
import { chunkSource, parseUploadRequest } from './lib/upload';

const dev = process.env.NODE_ENV !== 'production';
nextEnv.loadEnvConfig(process.cwd(), dev);

let config;
try {
  config = loadServerConfig();
} catch (e) {
  console.error(`[remote] ${(e as Error).message}`);
  process.exit(1);
}
if (config.fakeAuth) console.warn('[remote] DEV_FAKE_AUTH=1: authentication is BYPASSED (development only)');

const log = (msg: string) => console.log(`[remote] ${msg}`);
const ALERT_DELAY_MS = 2000;
const dataDir = process.env.DATA_DIR || null;
if (!dataDir && !dev) console.warn('[remote] DATA_DIR is not set: Bark settings are kept in memory only');
const pusher = new Pusher(new PushStore(dataDir && join(dataDir, 'push.json'), log), {
  log,
  iconUrl: config.publicUrl && `${config.publicUrl}/notify-icon.png`,
});
const relay = new Relay({
  log,
  // A moment later: Lite sends the agent's last message after the state that raised the alert.
  onAlert: (userId, a) =>
    void setTimeout(() => {
      const ctx = a.context();
      if (ctx) void pusher.notify(userId, alertText(a.alert, ctx, a.producerId));
    }, ALERT_DELAY_MS),
});
const notifyIcon = readFileSync(join(import.meta.dirname, 'assets', 'notify-icon.png'));
const deps: AuthDeps = { config, verify: createWorkosVerifier(config.acceptedClientIds) };

const app = next({ dev, hostname: config.host, port: config.port });
await app.prepare();
const handle = app.getRequestHandler();
const nextUpgrade = app.getUpgradeHandler();
// On its first request Next adds its own 'upgrade' listener to the request's server, which then also handles
// /ws/producer and /ws/viewer and closes them while our auth is still awaiting. Upgrades that are Next's go to
// `nextUpgrade` below, so keep Next from adding that listener.
// In dev Next's own listener is what answers /_next/hmr, and fake auth doesn't await, so leave it there.
if (!dev) (app as unknown as { didWebSocketSetup: boolean }).didWebSocketSetup = true;

/**
 * `GET /api/file?producer=&session=&path=`: a file an item lists, pulled from the window (PROTOCOL.md, "Files").
 * Native viewers only (a bearer token): the web page's cookie is refused, so nothing an agent wrote is ever served
 * to a browser from this origin. Always a download, never rendered here.
 */
async function serveFile(req: IncomingMessage, res: ServerResponse) {
  const answer = (status: number, error: string) => {
    if (res.headersSent) return void res.destroy();
    res.writeHead(status, { 'content-type': 'application/json', 'cache-control': 'no-store' });
    res.end(JSON.stringify({ error }));
  };
  if (req.method !== 'GET') return answer(405, 'GET only');
  const userId = await bearerUser(req, answer);
  if (!userId) return;
  const q = new URL(req.url ?? '', 'http://x').searchParams;
  const [producerId, sessionId, path] = [q.get('producer') ?? '', q.get('session') ?? '', q.get('path') ?? ''];
  if (!producerId || !sessionId || !path || producerId.length > 512 || sessionId.length > 512 || path.length > 4096) return answer(400, 'producer, session and path are needed');
  let ended = false;
  const cancel = relay.pullFile(
    userId,
    { producerId, sessionId, path },
    {
      start(size) {
        const name = path.split('/').pop() || 'file';
        res.writeHead(200, {
          'content-type': 'application/octet-stream',
          'content-length': String(size),
          'content-disposition': `attachment; filename*=UTF-8''${encodeURIComponent(name)}`,
          'x-content-type-options': 'nosniff',
          'cache-control': 'no-store',
        });
      },
      write(buf) {
        return new Promise((resolve) => {
          if (res.destroyed || res.write(buf)) return resolve();
          const done = () => {
            res.off('drain', done);
            res.off('close', done);
            resolve();
          };
          res.on('drain', done);
          res.on('close', done);
        });
      },
      end() {
        ended = true;
        res.end();
      },
      fail(status, error) {
        ended = true;
        // After the headers a short body is the only signal: the client sees fewer bytes than Content-Length.
        answer(status, error);
      },
    },
  );
  res.on('close', () => {
    if (!ended) cancel();
  });
}

/**
 * `POST /api/upload?producer=&session=&ext=`: an attachment, streamed to the window as `upload` chunks (PROTOCOL.md,
 * "Attachments"); answers `{path, size}`, where the window put it. Native viewers only (a bearer token), as files.
 * Everything that can be checked before the body is, and a refused request's body is never read.
 */
async function serveUpload(req: IncomingMessage, res: ServerResponse) {
  let finished = false;
  const send = (status: number, body: unknown) => {
    finished = true;
    if (res.headersSent || res.destroyed) return void res.destroy();
    // The body may be unread (or half read): close the connection rather than drain it.
    if (status !== 200) res.setHeader('connection', 'close');
    res.writeHead(status, { 'content-type': 'application/json', 'cache-control': 'no-store' });
    res.end(JSON.stringify(body));
  };
  const answer = (status: number, error: string) => send(status, { error });
  if (req.method !== 'POST') return answer(405, 'POST only');
  const userId = await bearerUser(req, answer);
  if (!userId) return;
  const parsed = parseUploadRequest(new URL(req.url ?? '', 'http://x').searchParams, req.headers);
  if (!parsed.ok) return answer(parsed.status, parsed.error);
  const cancel = relay.pushUpload(userId, parsed.req, chunkSource(req), {
    done: (path, size) => send(200, { path, size }),
    fail: answer,
  });
  res.on('close', () => {
    if (!finished) cancel();
  });
}

/** The signed-in user of a native viewer's request (a bearer token), or null after answering it. */
async function bearerUser(req: IncomingMessage, answer: (status: number, error: string) => void): Promise<string | null> {
  if (req.headers.authorization === undefined) return answer(401, 'a bearer token is needed'), null;
  try {
    return (await authenticateViewer(req, deps)).userId;
  } catch (e) {
    const kind = e instanceof AuthError ? e.kind : 'unavailable';
    if (!(e instanceof AuthError)) console.error('[remote] auth error', e);
    return answer(STATUS[kind][0], kind), null;
  }
}

async function readJson(req: IncomingMessage, max = 4096): Promise<unknown> {
  let size = 0;
  const parts: Buffer[] = [];
  for await (const chunk of req) {
    size += (chunk as Buffer).length;
    if (size > max) throw new Error('too large');
    parts.push(chunk as Buffer);
  }
  return JSON.parse(Buffer.concat(parts).toString('utf8') || 'null');
}

/**
 * `/api/push` (PROTOCOL.md, "Push"): the user's Bark setting, from the iPhone app (a bearer token, like files).
 * GET tells what is set (never the keys), PUT `{key, encryptionKey?}` sets it, DELETE removes it, and
 * POST `/api/push/test` sends a test push now.
 */
async function servePush(req: IncomingMessage, res: ServerResponse, test: boolean) {
  const send = (status: number, body: unknown) => {
    res.writeHead(status, { 'content-type': 'application/json', 'cache-control': 'no-store' });
    res.end(JSON.stringify(body));
  };
  const answer = (status: number, error: string) => send(status, { error });
  const userId = await bearerUser(req, answer);
  if (!userId) return;
  const store = pusher.store;
  if (test) {
    if (req.method !== 'POST') return answer(405, 'POST only');
    const c = store.get(userId);
    if (!c) return answer(409, 'Bark is not set up');
    const r = await pusher.send(c, {
      title: 'SplitGrid',
      subtitle: '',
      body: 'Bark works: notifications from your windows come here.',
      urgent: false,
      url: sessionLink('', ''),
      thread: 'test',
      group: 'SplitGrid',
    });
    return r.ok ? send(200, { ok: true }) : answer(502, r.error);
  }
  switch (req.method) {
    case 'GET':
      return send(200, { bark: barkInfo(store.get(userId)) });
    case 'PUT': {
      let body: unknown;
      try {
        body = await readJson(req);
      } catch {
        return answer(400, 'a JSON body is needed');
      }
      const r = parseBarkConfig(body);
      if (!r.ok) return answer(400, r.error);
      store.set(userId, r.config);
      return send(200, { bark: barkInfo(r.config) });
    }
    case 'DELETE':
      store.set(userId, null);
      return send(200, { bark: null });
    default:
      return answer(405, 'GET, PUT or DELETE');
  }
}

const server = createServer((req, res) => {
  const path = (req.url ?? '').split('?')[0];
  if (path === '/api/push' || path === '/api/push/test') {
    servePush(req, res, path === '/api/push/test').catch((e) => {
      console.error('[remote] push settings failed', e);
      if (!res.headersSent) res.writeHead(500);
      res.end();
    });
    return;
  }
  if (path === '/notify-icon.png') {
    res.writeHead(200, { 'content-type': 'image/png', 'content-length': String(notifyIcon.length), 'cache-control': 'public, max-age=86400' });
    res.end(notifyIcon);
    return;
  }
  if (path === '/api/file') {
    serveFile(req, res).catch((e) => {
      console.error('[remote] file failed', e);
      res.destroy();
    });
    return;
  }
  if (path === '/api/upload') {
    serveUpload(req, res).catch((e) => {
      console.error('[remote] upload failed', e);
      res.destroy();
    });
    return;
  }
  if (req.url === '/healthz') {
    res.writeHead(200, { 'content-type': 'application/json' });
    res.end(JSON.stringify({ ok: true, ...relay.stats() }));
    return;
  }
  void handle(req, res);
});

const wss = new WebSocketServer({ noServer: true, maxPayload: MAX_FRAME_BYTES, perMessageDeflate: false });

const alive = new WeakSet<WebSocket>();
function track(ws: WebSocket) {
  alive.add(ws);
  ws.on('pong', () => alive.add(ws));
}

function rejectHttp(socket: Duplex, status: number, text: string) {
  socket.write(`HTTP/1.1 ${status} ${text}\r\nConnection: close\r\nContent-Length: 0\r\n\r\n`);
  socket.destroy();
}

const STATUS: Record<AuthError['kind'], [number, string]> = {
  missing: [401, 'Unauthorized'],
  expired: [401, 'Unauthorized'],
  invalid: [401, 'Unauthorized'],
  unavailable: [503, 'Service Unavailable'],
  forbidden: [403, 'Forbidden'],
  origin: [403, 'Forbidden'],
};

async function onUpgrade(req: IncomingMessage, socket: Duplex, head: Buffer) {
  const path = (req.url ?? '').split('?')[0];
  if (path !== '/ws/producer' && path !== '/ws/viewer') {
    // HMR and anything else Next handles itself.
    return nextUpgrade(req, socket, head);
  }
  socket.on('error', () => socket.destroy());
  let userId: string;
  try {
    ({ userId } = path === '/ws/producer' ? await authenticateProducer(req, deps) : await authenticateViewer(req, deps));
  } catch (e) {
    const kind = e instanceof AuthError ? e.kind : 'unavailable';
    if (!(e instanceof AuthError)) console.error('[remote] auth error', e);
    log(`${path} rejected: ${kind}`);
    const [status, text] = STATUS[kind];
    return rejectHttp(socket, status, text);
  }
  wss.handleUpgrade(req, socket, head, (ws) => {
    track(ws);
    const conn = {
      send: (data: string) => {
        if (ws.readyState === ws.OPEN) ws.send(data);
      },
      close: (code: number, reason: string) => ws.close(code, reason),
    };
    const link = path === '/ws/producer' ? relay.connectProducer(userId, conn) : relay.connectViewer(userId, conn);
    ws.on('message', (data, isBinary) => {
      if (isBinary) return ws.close(CLOSE.protocol, 'text frames only');
      link.onMessage(data.toString('utf8'));
    });
    ws.on('close', () => link.onClose());
    ws.on('error', () => link.onClose());
  });
}

server.on('upgrade', (req, socket, head) => {
  onUpgrade(req, socket, head).catch((e) => {
    console.error('[remote] upgrade failed', e);
    socket.destroy();
  });
});

// Heartbeat: drop sockets that stopped answering pings (a sleeping laptop, a dead network), so producers go offline.
const heartbeat = setInterval(() => {
  for (const ws of wss.clients) {
    if (!alive.has(ws)) {
      ws.terminate();
      continue;
    }
    alive.delete(ws);
    ws.ping();
  }
}, 30_000);
const sweeper = setInterval(() => relay.sweep(), 5_000);

server.listen(config.port, config.host, () => {
  log(`listening on http://${config.host}:${config.port}${config.publicUrl ? ` (public ${config.publicUrl})` : ''} [${dev ? 'dev' : 'prod'}]`);
});

function shutdown() {
  clearInterval(heartbeat);
  clearInterval(sweeper);
  for (const ws of wss.clients) ws.close(1001, 'server shutting down');
  server.close(() => process.exit(0));
  setTimeout(() => process.exit(0), 3000).unref();
}
process.on('SIGTERM', shutdown);
process.on('SIGINT', shutdown);
