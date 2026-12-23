import { withAuth } from '@workos-inc/authkit-nextjs';
import { allowedUserIds, isAllowedUser } from '@/lib/config';
import { fakeAuthEnabled } from '@/lib/devauth';
import { signOutAction } from './actions';
import { RemoteApp } from './components/RemoteApp';

export const dynamic = 'force-dynamic';

export default async function Page() {
  if (fakeAuthEnabled()) return <RemoteApp userLabel="dev-user (fake auth)" devMode />;
  const { user } = await withAuth({ ensureSignedIn: true });
  if (!isAllowedUser(user.id, allowedUserIds())) {
    return (
      <div className="gate">
        <h1>Not allowed</h1>
        <p>
          {user.email} is signed in, but this relay only accepts its owner&apos;s account. Your WorkOS user id is{' '}
          <code>{user.id}</code>.
        </p>
        <form action={signOutAction}>
          <button type="submit" className="btn">
            Sign out
          </button>
        </form>
      </div>
    );
  }
  return <RemoteApp userLabel={user.email || user.id} devMode={false} />;
}
