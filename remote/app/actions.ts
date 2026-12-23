'use server';

import { signOut } from '@workos-inc/authkit-nextjs';
import { redirect } from 'next/navigation';
import { fakeAuthEnabled } from '@/lib/devauth';

export async function signOutAction() {
  if (fakeAuthEnabled()) redirect('/');
  await signOut();
}
