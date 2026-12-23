import { handleAuth } from '@workos-inc/authkit-nextjs';

// OAuth redirect target; register `<PUBLIC_URL>/callback` in the WorkOS dashboard.
export const GET = handleAuth({ returnPathname: '/', baseURL: process.env.PUBLIC_URL || undefined });
