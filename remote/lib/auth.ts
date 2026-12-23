// Authentication of the two WebSockets (used by server.ts; Node only).
//  - producer: `Authorization: Bearer <WorkOS access token>` from a Lite window.
//  - viewer:   the AuthKit session cookie (`wos-session`), unsealed with WORKOS_COOKIE_PASSWORD; the access token
//              inside it is verified the same way as a producer's, and the Origin must be our own page.
//              A native client (the iPhone app) sends `Authorization: Bearer <WorkOS access token>` instead; that
//              path skips the Origin check, since a browser can't set headers on a WebSocket.
//  The room is the token's `sub` in every case.
import { createHash, timingSafeEqual } from 'node:crypto';
import type { IncomingMessage } from 'node:http';
import { unsealData } from 'iron-session';
import { createRemoteJWKSet, decodeJwt, errors, jwtVerify, type JWTPayload } from 'jose';
import { isAllowedUser, type ServerConfig } from './config';
import { DEV_FAKE_USER } from './devauth';

export type AuthFailure = 'missing' | 'expired' | 'invalid' | 'unavailable' | 'forbidden' | 'origin';
export class AuthError extends Error {
  constructor(
    readonly kind: AuthFailure,
    message: string,
  ) {
    super(message);
  }
}

export interface VerifiedToken {
  userId: string;
}
export type TokenVerifier = (token: string) => Promise<VerifiedToken>;

// Same list as authkit-nextjs: never accept none/HS*/PS* even if a JWK omits `alg`.
const ALGORITHMS = ['RS256', 'ES256', 'ES384', 'ES512', 'EdDSA'];

// Agent and widget tokens are signed by the same environment key; only user access tokens count (as authkit does).
function isUserAccessToken(p: JWTPayload): boolean {
  return (
    typeof p.sid === 'string' &&
    typeof p.auth_time === 'number' &&
    (p.sub_profile === undefined || p.sub_profile === 'user') &&
    p.sub_type === undefined
  );
}

// WorkOS issuer: `https://api.workos.com/user_management/<clientId>` (or a custom auth domain).
function clientIdFromIss(iss: unknown): string | null {
  if (typeof iss !== 'string') return null;
  const m = iss.match(/^https:\/\/[^/]+\/user_management\/(client_[A-Za-z0-9]+)$/);
  return m ? m[1] : null;
}

/**
 * Verifies WorkOS access tokens. The token's own `iss` names the client that signed it; that client must be in
 * `acceptedClientIds`, and the signature is checked against that client's JWKS.
 */
export function createWorkosVerifier(acceptedClientIds: string[], apiHost = process.env.WORKOS_API_HOSTNAME || 'api.workos.com'): TokenVerifier {
  const jwks = new Map<string, ReturnType<typeof createRemoteJWKSet>>();
  const jwksFor = (clientId: string) => {
    let set = jwks.get(clientId);
    if (!set) {
      set = createRemoteJWKSet(new URL(`https://${apiHost}/sso/jwks/${clientId}`));
      jwks.set(clientId, set);
    }
    return set;
  };
  return async (token) => {
    let unverified: JWTPayload;
    try {
      unverified = decodeJwt(token);
    } catch {
      throw new AuthError('invalid', 'malformed token');
    }
    const client = clientIdFromIss(unverified.iss);
    if (!client || !acceptedClientIds.includes(client)) throw new AuthError('invalid', 'token issuer not accepted');
    let payload: JWTPayload;
    try {
      ({ payload } = await jwtVerify(token, jwksFor(client), { issuer: unverified.iss as string, algorithms: ALGORITHMS }));
    } catch (e) {
      if (e instanceof errors.JWTExpired) throw new AuthError('expired', 'token expired');
      if (e instanceof errors.JOSEError && !(e instanceof errors.JWKSTimeout)) throw new AuthError('invalid', `token rejected: ${e.code}`);
      throw new AuthError('unavailable', 'could not check the token');
    }
    if (!isUserAccessToken(payload)) throw new AuthError('invalid', 'not a user access token');
    if (typeof payload.sub !== 'string' || !payload.sub) throw new AuthError('invalid', 'token has no sub');
    return { userId: payload.sub };
  };
}

export function bearerToken(header: string | string[] | undefined): string | null {
  const h = Array.isArray(header) ? header[0] : header;
  const m = h?.match(/^Bearer\s+(\S+)\s*$/i);
  return m ? m[1] : null;
}

export function readCookie(header: string | undefined, name: string): string | null {
  if (!header) return null;
  for (const part of header.split(';')) {
    const eq = part.indexOf('=');
    if (eq < 0) continue;
    if (part.slice(0, eq).trim() !== name) continue;
    const v = part.slice(eq + 1).trim();
    try {
      return decodeURIComponent(v);
    } catch {
      return v;
    }
  }
  return null;
}

/** Unseals an AuthKit session cookie and returns the access token inside, or null. */
export async function accessTokenFromSessionCookie(sealed: string, password: string): Promise<string | null> {
  try {
    const session = await unsealData<{ accessToken?: unknown }>(sealed, { password });
    return typeof session?.accessToken === 'string' && session.accessToken ? session.accessToken : null;
  } catch {
    return null;
  }
}

/** Cross-site WebSocket hijacking guard: the viewer socket must come from our own page. */
export function originAllowed(req: IncomingMessage, publicUrl: string | null): boolean {
  const origin = req.headers.origin;
  if (!origin) return false;
  let o: URL;
  try {
    o = new URL(origin);
  } catch {
    return false;
  }
  if (publicUrl) return o.origin === new URL(publicUrl).origin;
  return o.host === req.headers.host;
}

export interface AuthDeps {
  config: Pick<ServerConfig, 'cookieName' | 'cookiePassword' | 'allowedUserIds' | 'publicUrl' | 'fakeAuth'> & Partial<Pick<ServerConfig, 'demo'>>;
  verify: TokenVerifier;
}

function gate(userId: string, deps: AuthDeps): VerifiedToken {
  if (!isAllowedUser(userId, deps.config.allowedUserIds)) throw new AuthError('forbidden', 'user not allowed');
  return { userId };
}

export async function authenticateProducer(req: IncomingMessage, deps: AuthDeps): Promise<VerifiedToken> {
  const token = bearerToken(req.headers.authorization);
  if (!token) throw new AuthError('missing', 'no bearer token');
  if (deps.config.fakeAuth && token.startsWith('dev:')) return { userId: token.slice(4) || DEV_FAKE_USER };
  const demo = deps.config.demo;
  if (demo && token.startsWith('demo:')) {
    // Compared as hashes: equal length, constant time.
    const digest = (s: string) => createHash('sha256').update(s).digest();
    if (!timingSafeEqual(digest(token.slice(5)), digest(demo.key))) throw new AuthError('invalid', 'bad demo key');
    return gate(demo.userId, deps);
  }
  const { userId } = await deps.verify(token);
  return gate(userId, deps);
}

export async function authenticateViewer(req: IncomingMessage, deps: AuthDeps): Promise<VerifiedToken> {
  // A bearer header decides the path: a malformed one is refused, never retried with the cookie.
  if (req.headers.authorization !== undefined) {
    const token = bearerToken(req.headers.authorization);
    if (!token) throw new AuthError('invalid', 'malformed bearer token');
    if (deps.config.fakeAuth) return { userId: (token.startsWith('dev:') && token.slice(4)) || DEV_FAKE_USER };
    const { userId } = await deps.verify(token);
    return gate(userId, deps);
  }
  if (!originAllowed(req, deps.config.publicUrl)) throw new AuthError('origin', 'origin not allowed');
  if (deps.config.fakeAuth) return { userId: DEV_FAKE_USER };
  const sealed = readCookie(req.headers.cookie, deps.config.cookieName);
  if (!sealed) throw new AuthError('missing', 'no session cookie');
  const token = await accessTokenFromSessionCookie(sealed, deps.config.cookiePassword);
  if (!token) throw new AuthError('invalid', 'bad session cookie');
  const { userId } = await deps.verify(token);
  return gate(userId, deps);
}
