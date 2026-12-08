import { withAuth } from '@workos-inc/authkit-nextjs';
import { NextResponse } from 'next/server';
import { fakeAuthEnabled } from '@/lib/devauth';

export const dynamic = 'force-dynamic';

// Hit by the viewer before it reconnects its socket: going through proxy.ts refreshes an expiring session cookie.
export async function GET() {
  if (fakeAuthEnabled()) return NextResponse.json({ ok: true });
  const { user } = await withAuth();
  if (!user) return NextResponse.json({ ok: false }, { status: 401, headers: { 'cache-control': 'no-store' } });
  return NextResponse.json({ ok: true }, { headers: { 'cache-control': 'no-store' } });
}
