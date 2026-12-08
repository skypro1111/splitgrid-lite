// Dev-only auth bypass, for checking the UI with scripts/fake-producer.ts without WorkOS.
// Active only when NODE_ENV=development AND DEV_FAKE_AUTH=1; inert in every other case (and so in `next build`
// output and `npm start`, which run with NODE_ENV=production).

export const DEV_FAKE_USER = 'dev-user';

export function fakeAuthEnabled(env: Record<string, string | undefined> = process.env): boolean {
  return env.NODE_ENV === 'development' && env.DEV_FAKE_AUTH === '1';
}
