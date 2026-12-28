// Server configuration from the environment. Read lazily (not at import) so `next build` works without a .env.
import { loadFcmConfig, type FcmConfig } from './fcm';

export { loadFcmConfig, type FcmConfig };

export interface ServerConfig {
  port: number;
  host: string;
  publicUrl: string | null;
  clientId: string;
  cookiePassword: string;
  cookieName: string;
  acceptedClientIds: string[];
  allowedUserIds: string[];
  fakeAuth: boolean;
  /** A demo window's producer (`Bearer demo:<key>`, e.g. the fake producer for App Review) for one user; null: none. */
  demo: { key: string; userId: string } | null;
  /** Firebase Cloud Messaging service account config (from FCM_SERVICE_ACCOUNT_JSON or FCM_SERVICE_ACCOUNT_FILE); null: off. */
  fcm: FcmConfig | null;
}

const list = (v: string | undefined) =>
  (v ?? '')
    .split(',')
    .map((s) => s.trim())
    .filter(Boolean);

export function allowedUserIds(env: Record<string, string | undefined> = process.env): string[] {
  return list(env.ALLOWED_USER_IDS);
}

/** Whether `userId` may use the relay. `*` = any signed-in user; empty = anyone (only allowed in development). */
export function isAllowedUser(userId: string, allowed: string[]): boolean {
  return allowed.length === 0 || allowed.includes('*') || allowed.includes(userId);
}

/** Loads and validates the config; throws with a readable message naming what is missing. */
export function loadServerConfig(env: Record<string, string | undefined> = process.env): ServerConfig {
  const dev = env.NODE_ENV === 'development';
  const fakeAuth = dev && env.DEV_FAKE_AUTH === '1';
  const missing: string[] = [];
  const need = (name: string) => {
    const v = env[name];
    if (!v) missing.push(name);
    return v ?? '';
  };
  // With the dev bypass the WorkOS settings may be absent (the UI then only works through the bypass).
  const clientId = fakeAuth ? (env.WORKOS_CLIENT_ID ?? '') : need('WORKOS_CLIENT_ID');
  const cookiePassword = fakeAuth ? (env.WORKOS_COOKIE_PASSWORD ?? '') : need('WORKOS_COOKIE_PASSWORD');
  if (!fakeAuth) need('NEXT_PUBLIC_WORKOS_REDIRECT_URI');
  const publicUrl = (dev ? env.PUBLIC_URL : need('PUBLIC_URL'))?.replace(/\/$/, '') || null;
  const allowed = list(env.ALLOWED_USER_IDS);
  if (!dev && allowed.length === 0) missing.push('ALLOWED_USER_IDS');
  if (missing.length) throw new Error(`Missing required env: ${missing.join(', ')} (see .env.example)`);
  if (cookiePassword && cookiePassword.length < 32) throw new Error('WORKOS_COOKIE_PASSWORD must be at least 32 characters');
  const demoKey = env.DEMO_PRODUCER_KEY ?? '';
  const demoUser = env.DEMO_USER_ID ?? '';
  if (demoKey && demoKey.length < 32) throw new Error('DEMO_PRODUCER_KEY must be at least 32 characters');
  if (!demoKey !== !demoUser) throw new Error('DEMO_PRODUCER_KEY and DEMO_USER_ID go together');
  return {
    port: Number(env.PORT ?? 3000),
    host: env.HOST ?? (dev ? 'localhost' : '127.0.0.1'),
    publicUrl,
    clientId,
    cookiePassword,
    cookieName: env.WORKOS_COOKIE_NAME || 'wos-session',
    acceptedClientIds: [...new Set([clientId, ...list(env.ACCEPTED_TOKEN_CLIENT_IDS)].filter(Boolean))],
    allowedUserIds: allowed,
    fakeAuth,
    demo: demoKey ? { key: demoKey, userId: demoUser } : null,
    fcm: loadFcmConfig(env),
  };
}
