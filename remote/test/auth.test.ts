import type { IncomingMessage } from 'node:http';
import { sealData } from 'iron-session';
import { describe, expect, it } from 'vitest';
import { AuthError, authenticateProducer, authenticateViewer, bearerToken, readCookie, type AuthDeps, type TokenVerifier } from '../lib/auth';
import { isAllowedUser, loadServerConfig } from '../lib/config';
import { fakeAuthEnabled } from '../lib/devauth';

const PASSWORD = 'test-cookie-password-that-is-long-enough-123';

// Accepts "tok:<sub>" only ("exp:..." is an expired one); no network, no WorkOS.
const verify: TokenVerifier = async (token) => {
  if (token.startsWith('tok:')) return { userId: token.slice(4) };
  if (token.startsWith('exp:')) throw new AuthError('expired', 'token expired');
  throw new AuthError('invalid', 'bad token');
};

function deps(over: Partial<AuthDeps['config']> = {}): AuthDeps {
  return {
    verify,
    config: { cookieName: 'wos-session', cookiePassword: PASSWORD, allowedUserIds: ['user_a'], publicUrl: 'https://remote.example.test', fakeAuth: false, ...over },
  };
}

const req = (headers: Record<string, string>) => ({ headers }) as unknown as IncomingMessage;

async function kind(p: Promise<unknown>): Promise<string> {
  try {
    await p;
    return 'ok';
  } catch (e) {
    return e instanceof AuthError ? e.kind : 'other';
  }
}

describe('producer auth', () => {
  it('lets the demo producer in as the demo user only, with its key', async () => {
    const demo = { key: 'k'.repeat(40), userId: 'user_a' };
    await expect(authenticateProducer(req({ authorization: `Bearer demo:${demo.key}` }), deps({ demo }))).resolves.toEqual({ userId: 'user_a' });
    expect(await kind(authenticateProducer(req({ authorization: 'Bearer demo:wrong' }), deps({ demo })))).toBe('invalid');
    expect(await kind(authenticateProducer(req({ authorization: `Bearer demo:${demo.key}` }), deps()))).toBe('invalid');
    // Still under the allowlist.
    expect(await kind(authenticateProducer(req({ authorization: `Bearer demo:${demo.key}` }), deps({ demo: { ...demo, userId: 'user_b' } })))).toBe('forbidden');
    // Viewers never take it.
    expect(await kind(authenticateViewer(req({ authorization: `Bearer demo:${demo.key}` }), deps({ demo })))).toBe('invalid');
  });

  it('takes the room from the verified token and applies the allowlist', async () => {
    await expect(authenticateProducer(req({ authorization: 'Bearer tok:user_a' }), deps())).resolves.toEqual({ userId: 'user_a' });
    expect(await kind(authenticateProducer(req({ authorization: 'Bearer tok:user_b' }), deps()))).toBe('forbidden');
    expect(await kind(authenticateProducer(req({ authorization: 'Bearer junk' }), deps()))).toBe('invalid');
    expect(await kind(authenticateProducer(req({}), deps()))).toBe('missing');
  });

  it('accepts the dev token only with fake auth on', async () => {
    expect(await kind(authenticateProducer(req({ authorization: 'Bearer dev:someone' }), deps()))).toBe('invalid');
    await expect(authenticateProducer(req({ authorization: 'Bearer dev:someone' }), deps({ fakeAuth: true }))).resolves.toEqual({ userId: 'someone' });
  });
});

describe('viewer auth', () => {
  const origin = 'https://remote.example.test';
  it('unseals the AuthKit cookie and verifies the access token inside', async () => {
    const sealed = await sealData({ accessToken: 'tok:user_a', refreshToken: 'r', user: { id: 'user_a' } }, { password: PASSWORD, ttl: 0 });
    const cookie = `other=1; wos-session=${encodeURIComponent(sealed)}`;
    await expect(authenticateViewer(req({ origin, cookie }), deps())).resolves.toEqual({ userId: 'user_a' });
  });

  it('rejects a cookie sealed with another password, a missing cookie, a foreign user and a foreign origin', async () => {
    const wrong = await sealData({ accessToken: 'tok:user_a' }, { password: 'another-password-of-sufficient-length-xyz', ttl: 0 });
    expect(await kind(authenticateViewer(req({ origin, cookie: `wos-session=${wrong}` }), deps()))).toBe('invalid');
    expect(await kind(authenticateViewer(req({ origin }), deps()))).toBe('missing');
    const b = await sealData({ accessToken: 'tok:user_b' }, { password: PASSWORD, ttl: 0 });
    expect(await kind(authenticateViewer(req({ origin, cookie: `wos-session=${b}` }), deps()))).toBe('forbidden');
    const a = await sealData({ accessToken: 'tok:user_a' }, { password: PASSWORD, ttl: 0 });
    expect(await kind(authenticateViewer(req({ origin: 'https://evil.example.test', cookie: `wos-session=${a}` }), deps()))).toBe('origin');
    expect(await kind(authenticateViewer(req({ cookie: `wos-session=${a}` }), deps()))).toBe('origin');
  });

  it('without PUBLIC_URL, the origin must match the Host header', async () => {
    const a = await sealData({ accessToken: 'tok:user_a' }, { password: PASSWORD, ttl: 0 });
    const d = deps({ publicUrl: null });
    await expect(authenticateViewer(req({ origin: 'http://localhost:3000', host: 'localhost:3000', cookie: `wos-session=${a}` }), d)).resolves.toEqual({ userId: 'user_a' });
    expect(await kind(authenticateViewer(req({ origin: 'http://localhost:4000', host: 'localhost:3000', cookie: `wos-session=${a}` }), d))).toBe('origin');
  });

  it('fake auth lets any same-origin viewer in as the dev user', async () => {
    await expect(authenticateViewer(req({ origin }), deps({ fakeAuth: true }))).resolves.toEqual({ userId: 'dev-user' });
  });
});

describe('viewer auth with a bearer token (native app)', () => {
  const origin = 'https://remote.example.test';
  const sealedA = () => sealData({ accessToken: 'tok:user_a' }, { password: PASSWORD, ttl: 0 });

  it('accepts a verified token without any Origin, and from a foreign one', async () => {
    await expect(authenticateViewer(req({ authorization: 'Bearer tok:user_a' }), deps())).resolves.toEqual({ userId: 'user_a' });
    await expect(authenticateViewer(req({ authorization: 'Bearer tok:user_a', origin: 'https://evil.example.test' }), deps())).resolves.toEqual({
      userId: 'user_a',
    });
  });

  it('gives 401 kinds for a bad, expired or malformed token, and 403 for a user not on the list', async () => {
    expect(await kind(authenticateViewer(req({ authorization: 'Bearer junk' }), deps()))).toBe('invalid');
    expect(await kind(authenticateViewer(req({ authorization: 'Bearer exp:user_a' }), deps()))).toBe('expired');
    expect(await kind(authenticateViewer(req({ authorization: 'Bearer tok:user_b' }), deps()))).toBe('forbidden');
    expect(await kind(authenticateViewer(req({ authorization: 'Basic abc' }), deps()))).toBe('invalid');
    expect(await kind(authenticateViewer(req({ authorization: '' }), deps()))).toBe('invalid');
  });

  it('never falls through to a valid cookie when the bearer is bad', async () => {
    const cookie = `wos-session=${await sealedA()}`;
    expect(await kind(authenticateViewer(req({ authorization: 'Basic abc', origin, cookie }), deps()))).toBe('invalid');
    expect(await kind(authenticateViewer(req({ authorization: 'Bearer junk', origin, cookie }), deps()))).toBe('invalid');
    expect(await kind(authenticateViewer(req({ authorization: 'Bearer tok:user_b', origin, cookie }), deps()))).toBe('forbidden');
  });

  it('leaves the cookie path and its Origin check as they were', async () => {
    const cookie = `wos-session=${await sealedA()}`;
    await expect(authenticateViewer(req({ origin, cookie }), deps())).resolves.toEqual({ userId: 'user_a' });
    expect(await kind(authenticateViewer(req({ cookie }), deps()))).toBe('origin');
    expect(await kind(authenticateViewer(req({ origin: 'https://evil.example.test', cookie }), deps()))).toBe('origin');
  });

  it('fake auth accepts a bearer as the dev user (or the `dev:<user>` it names), without Origin', async () => {
    const d = deps({ fakeAuth: true });
    await expect(authenticateViewer(req({ authorization: 'Bearer anything' }), d)).resolves.toEqual({ userId: 'dev-user' });
    await expect(authenticateViewer(req({ authorization: 'Bearer dev:' }), d)).resolves.toEqual({ userId: 'dev-user' });
    await expect(authenticateViewer(req({ authorization: 'Bearer dev:someone' }), d)).resolves.toEqual({ userId: 'someone' });
    expect(await kind(authenticateViewer(req({ authorization: 'Basic abc' }), d))).toBe('invalid');
    expect(await kind(authenticateViewer(req({}), d))).toBe('origin');
  });
});

describe('dev bypass gate and config', () => {
  it('is on only with NODE_ENV=development and DEV_FAKE_AUTH=1', () => {
    expect(fakeAuthEnabled({ NODE_ENV: 'development', DEV_FAKE_AUTH: '1' })).toBe(true);
    expect(fakeAuthEnabled({ NODE_ENV: 'production', DEV_FAKE_AUTH: '1' })).toBe(false);
    expect(fakeAuthEnabled({ NODE_ENV: 'test', DEV_FAKE_AUTH: '1' })).toBe(false);
    expect(fakeAuthEnabled({ NODE_ENV: 'development', DEV_FAKE_AUTH: 'true' })).toBe(false);
    expect(fakeAuthEnabled({ NODE_ENV: 'development' })).toBe(false);
    expect(loadServerConfig({ NODE_ENV: 'production', DEV_FAKE_AUTH: '1', ...prodEnv }).fakeAuth).toBe(false);
  });

  const prodEnv = {
    WORKOS_CLIENT_ID: 'client_TEST',
    WORKOS_COOKIE_PASSWORD: PASSWORD,
    NEXT_PUBLIC_WORKOS_REDIRECT_URI: 'https://remote.example.test/callback',
    PUBLIC_URL: 'https://remote.example.test/',
    ALLOWED_USER_IDS: 'user_a, user_b',
  };

  it('requires ALLOWED_USER_IDS and the WorkOS settings outside development', () => {
    const c = loadServerConfig({ NODE_ENV: 'production', ...prodEnv });
    expect(c.allowedUserIds).toEqual(['user_a', 'user_b']);
    expect(c.publicUrl).toBe('https://remote.example.test');
    expect(c.acceptedClientIds).toEqual(['client_TEST']);
    expect(() => loadServerConfig({ NODE_ENV: 'production', ...prodEnv, ALLOWED_USER_IDS: '' })).toThrow(/ALLOWED_USER_IDS/);
    expect(() => loadServerConfig({ NODE_ENV: 'production', ...prodEnv, WORKOS_CLIENT_ID: '' })).toThrow(/WORKOS_CLIENT_ID/);
    expect(loadServerConfig({ NODE_ENV: 'development', ...prodEnv, ALLOWED_USER_IDS: '' }).allowedUserIds).toEqual([]);
    expect(loadServerConfig({ NODE_ENV: 'development', DEV_FAKE_AUTH: '1' }).fakeAuth).toBe(true);
  });

  it('lets any user in with *', () => {
    const c = loadServerConfig({ NODE_ENV: 'production', ...prodEnv, ALLOWED_USER_IDS: '*' });
    expect(isAllowedUser('user_z', c.allowedUserIds)).toBe(true);
    expect(isAllowedUser('user_z', ['user_a'])).toBe(false);
  });

  it('parses headers', () => {
    expect(bearerToken('Bearer abc.def')).toBe('abc.def');
    expect(bearerToken('Basic abc')).toBeNull();
    expect(readCookie('a=1; wos-session=x%3Dy; b=2', 'wos-session')).toBe('x=y');
    expect(readCookie('a=1', 'wos-session')).toBeNull();
  });
});
