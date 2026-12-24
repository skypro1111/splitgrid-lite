# SplitGrid Remote

Shows the agent sessions (Claude Code, Antigravity, Codex) of SplitGrid Lite windows as chats in a web page, and
sends prompts, interrupts and answers to Claude Code's permission prompts and questions back. One Node process
serves the Next.js UI and both WebSockets; the wire protocol is in [PROTOCOL.md](PROTOCOL.md).

```
Lite window ──/ws/producer (Bearer WorkOS access token)──► relay (server.ts) ──/ws/viewer (session cookie, or Bearer)──► browser / iPhone app
```

## Auth

- **Web pages**: WorkOS AuthKit (`@workos-inc/authkit-nextjs`). `proxy.ts` keeps the sealed `wos-session` cookie
  fresh and sends signed-out visitors to sign-in; `/callback` finishes the OAuth flow. Google sign-in is configured
  on the WorkOS side.
- **`/ws/viewer`**: the `Origin` must be `PUBLIC_URL`; the relay unseals `wos-session` with
  `WORKOS_COOKIE_PASSWORD` (iron-session, as AuthKit does) and verifies the access token inside against WorkOS JWKS.
  A refused upgrade gets an HTTP 401/403; the page then calls `/api/session` (which refreshes the cookie through
  `proxy.ts`) and reconnects, or shows "Signed out".
  A native client (the iPhone app) sends `Authorization: Bearer <WorkOS access token>` instead (PKCE against the
  same WorkOS client, as Lite does); it is verified like a producer's token and needs no `Origin`, since browsers
  can't set headers on a WebSocket. A malformed bearer gets a 401 and the cookie is not tried.
- **`/ws/producer`**: `Authorization: Bearer <WorkOS access token>`, verified against the JWKS of the client named
  in its `iss` (must be `WORKOS_CLIENT_ID` or in `ACCEPTED_TOKEN_CLIENT_IDS`). Only user access tokens count.
- In both, the room is the token's `sub`, and `ALLOWED_USER_IDS` must list it, or be `*` to let any
  signed-in user in (required unless `NODE_ENV=development`). Tokens are checked when a socket opens.

## WorkOS setup (dashboard, once)

1. AuthKit application: copy the **Client ID**.
2. **Redirect URIs**: add `<PUBLIC_URL>/callback` (e.g. `https://remote.example.com/callback`; for local runs
   `http://localhost:3000/callback`). Lite's own loopback redirect is registered separately.
3. Set the **Initiate login URI** to `<PUBLIC_URL>/login` and a sign-out redirect to `<PUBLIC_URL>/`.
4. Enable the Google connection.
5. After the first login the page shows your user id if it isn't allowed yet; put it in `ALLOWED_USER_IDS`.

## Run locally

```sh
cd remote
cp .env.example .env          # fill in WORKOS_*; PUBLIC_URL=http://localhost:3000
npm install
npm run dev                   # http://localhost:3000
```

Without WorkOS, to look at the UI with synthetic data:

```sh
DEV_FAKE_AUTH=1 npm run dev                   # login bypassed (development only)
npm run fake-producer                         # second terminal: two fake windows with made-up sessions
# other port: DEV_FAKE_AUTH=1 PORT=3100 npm run dev; RELAY_URL=ws://localhost:3100 npm run fake-producer
```

`DEV_FAKE_AUTH` only works with `NODE_ENV=development` (what `npm run dev` sets); `npm start` ignores it.
In that mode a bearer viewer (e.g. the iOS simulator) is let in as `dev-user` with any token (`dev:<user>` picks
the room, as for producers).

## Scripts

| | |
|---|---|
| `npm run dev` | dev server with HMR (`tsx watch server.ts`) |
| `npm run build` | `next build` |
| `npm start` | production server (`NODE_ENV=production tsx server.ts`), after `build` |
| `npm run typecheck` | `tsc --noEmit` |
| `npm test` | vitest: relay state machine, auth, view state |
| `npm run fake-producer` | dev-only synthetic Lite windows |

`GET /healthz` returns room/producer/viewer counts (no user data).

## Deploy behind nginx

Run `npm run build && npm start` with `HOST=127.0.0.1`. nginx terminates TLS and must pass WebSocket upgrades:

```nginx
location / {
    proxy_pass http://127.0.0.1:3000;
    proxy_http_version 1.1;
    proxy_set_header Upgrade $http_upgrade;        # WebSocket upgrade
    proxy_set_header Connection "upgrade";
    proxy_set_header Host $host;
    proxy_set_header X-Forwarded-For $remote_addr;
    proxy_set_header X-Forwarded-Proto $scheme;    # AuthKit sets the cookie Secure from this
    proxy_read_timeout 1h;                          # idle sockets; the relay pings every 30 s
    client_max_body_size 2m;
}
# Attachments (PROTOCOL.md, "Attachments"): up to 25 MB, streamed to the window as it arrives.
location = /api/upload {
    proxy_pass http://127.0.0.1:3000;
    proxy_http_version 1.1;
    proxy_set_header Host $host;
    proxy_set_header X-Forwarded-For $remote_addr;
    client_max_body_size 26m;
    proxy_request_buffering off;                    # keep the relay's backpressure end to end
}
```

The relay keeps no session data (PROTOCOL.md): it forwards what Lite windows stream to the viewers connected at
that moment, and holds only each online window's hello in memory. Of a window still on Lite 0.1.0 (protocol v1) it
also keeps a bounded copy while it is online, so that window keeps working (PROTOCOL.md, "v1 producers
(compatibility)"). A restart costs nothing but reconnects. The one
thing on disk is the push settings (PROTOCOL.md, "Push": Bark keys, the phones registered for native pushes, mutes), kept in `$DATA_DIR/push.json`: give `DATA_DIR` a volume (`-v ~/splitgrid-remote/data:/data -e
DATA_DIR=/data`) so they survive a redeploy. Native pushes also need the APNs key: put the `.p8` in that volume and
set `APNS_KEY_FILE`, `APNS_KEY_ID` and `APNS_TEAM_ID` (see `.env.example`); the log says `APNs on` at start.

## Layout

| Path | |
|---|---|
| `server.ts` | HTTP server: Next handler, WebSocket upgrades, heartbeat, sweeper |
| `lib/protocol.ts` | wire types and zod validators |
| `lib/relay.ts` | relay state machine (rooms, producers, backlog, commands, rate limit), transport-free |
| `lib/auth.ts` | token verification (jose + WorkOS JWKS), cookie unsealing, origin check |
| `lib/config.ts`, `lib/devauth.ts` | env config, the dev-only bypass gate |
| `lib/viewstore.ts`, `lib/items.ts` | UI state reducer and tree grouping; item merging shared with the relay |
| `proxy.ts`, `app/` | Next.js: AuthKit session handling, `/callback`, `/login`, `/api/session`, the UI |
| `scripts/fake-producer.ts` | synthetic producer for development |
| `test/` | vitest suites |
