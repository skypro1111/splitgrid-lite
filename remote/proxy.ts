// Session handling for the web pages: AuthKit refreshes the sealed `wos-session` cookie here, and unauthenticated
// page requests are sent to sign-in. The WebSockets don't pass through this (server.ts authenticates them).
import { NextResponse, type NextRequest } from 'next/server';
import { applyResponseHeaders, authkit, handleAuthkitHeaders, partitionAuthkitHeaders } from '@workos-inc/authkit-nextjs';
import { fakeAuthEnabled } from './lib/devauth';

export default async function proxy(request: NextRequest) {
  if (fakeAuthEnabled()) return NextResponse.next();
  const { session, headers, authorizationUrl } = await authkit(request);
  if (!session.user) {
    // The viewer socket asks /api/session to refresh its cookie; answer it with a status, not a redirect.
    if (request.nextUrl.pathname.startsWith('/api/')) {
      const res = NextResponse.json({ ok: false }, { status: 401 });
      applyResponseHeaders(res, partitionAuthkitHeaders(request, headers).responseHeaders);
      return res;
    }
    if (authorizationUrl) return handleAuthkitHeaders(request, headers, { redirect: authorizationUrl });
  }
  return handleAuthkitHeaders(request, headers);
}

export const config = {
  // Everything but static assets, the auth routes and the health check.
  matcher: ['/((?!_next/static|_next/image|favicon.ico|icon.svg|callback|login|healthz).*)'],
};
