import { useRef, useState } from 'react';
import { Button } from './components/ui/button.tsx';
import { Input } from './components/ui/input.tsx';
import { ConfirmChange, HubPanel, useHubRead } from './HubPanel.tsx';
import { message } from './hubRequest.ts';
import type { ProfileSettings } from './profileSettings.ts';
import { changeLink, reviewLink, signInRoute, type LinkChange, type Links } from './signInLinks.ts';

export function CompanyAccount({ company }: { company: NonNullable<ProfileSettings['company']> }) {
  const [action, select] = useState<'link' | 'unlink'>();
  const [notice, report] = useState('');
  const password = useRef<HTMLInputElement>(null);
  const [filled, ready] = useState(false);
  return <div className="mt-4 grid gap-2 border-t border-border pt-4 wrap-anywhere">
    <p className="font-medium">Company sign-in</p>
    {company.proxySession && <p className="detail">This session uses your company sign-in.</p>}
    {!company.links.length && <p className="detail">No linked company account.</p>}
    {company.links.map(row => <div key={JSON.stringify([row.issuer, row.subject])}>{row.subject} · {row.issuer}
      <p className="detail">{row.confirmed ? 'Confirmed' : 'Unconfirmed'} · Linked {new Date(row.linked * 1000).toLocaleString()}</p>
    </div>)}
    <div className="flex flex-wrap gap-2">
      <Button size="sm" variant="outline" aria-haspopup="dialog" onClick={() => select('link')}>Link or confirm…</Button>
      {!!company.links.length && <Button size="sm" variant="outline" aria-haspopup="dialog" onClick={() => select('unlink')}>Unlink…</Button>}
    </div>
    {notice && <p role="status">{notice}</p>}
    {action && <ConfirmChange title={action === 'link' ? 'Link your current company sign-in?' : 'Unlink company sign-ins?'}
      action={action === 'link' ? 'Link sign-in' : 'Unlink'} destructive={action === 'unlink'} disabled={!filled}
      close={() => { select(undefined); ready(false); }}
      confirm={async () => {
        const value = password.current?.value;
        if (!value) throw Error('Enter your password.');
        password.current!.value = '';
        await company.change(action, value);
        report(action === 'link' ? 'Sign-in linked.' : 'Company sign-ins removed.');
      }}>
      <p>{action === 'link' ? 'Make sure you are using your own company account. It will be able to sign in without your Fleet password.'
        : 'This ends sessions opened by this provider, including this one if you signed in that way.'}</p>
      <label>Current Fleet password<Input ref={password} type="password" autoComplete="current-password" required
        onChange={event => ready(!!event.target.value)} /></label>
    </ConfirmChange>}
  </div>;
}

export function SignInLinks({ allowed, email }: { allowed: boolean; email?: string }) {
  const read = useHubRead<Links>(signInRoute, 0);
  const [review, select] = useState<LinkChange>();
  const [notice, report] = useState('');
  const [error, fail] = useState('');
  const form = useRef<HTMLFormElement>(null);
  return <div className="grid min-w-0 gap-3 wrap-anywhere">
    <h2>Company sign-in links</h2>
    <HubPanel read={read} label="sign-in links">{data => {
      const edit = !!(allowed && data.issuer && email);
      return <>
        <p>{data.issuer ? 'Issuer · ' + data.issuer : 'Set up a sign-in proxy on the hub computer before linking accounts.'}</p>
        <p className="detail">Removed people blocked from rejoining · {data.removed_people}
          {data.removed_people_full && ' · The list is full.'}</p>
        <p className="detail">Manage your own company sign-in in <a href="#profile" className="underline">Profile</a>.</p>
        {edit && <form ref={form} className="flex flex-wrap items-end gap-2" onSubmit={event => {
          event.preventDefault();
          const fields = new FormData(event.currentTarget);
          fail('');
          try { select(reviewLink(data, email, String(fields.get('email')), String(fields.get('subject')))); }
          catch (error) { fail(message(error)); }
        }}>
          <label>Member email<Input type="email" name="email" autoComplete="off" required /></label>
          <label>Provider subject<Input name="subject" autoComplete="off" maxLength={120} required /></label>
          <Button hub type="submit" aria-haspopup="dialog">Review link…</Button>
        </form>}
        {error && <p role="alert" className="text-error">{error}</p>}
        {notice && <p role="status">{notice}</p>}
        {!data.links.length && <p>No linked accounts.</p>}
        <ul>{data.links.map(row => <li key={JSON.stringify([row.issuer, row.subject])} className="flex flex-wrap items-center gap-2">
          <div className="min-w-0 flex-1 basis-48">{row.email} · {row.role}
            <p className="detail">{row.subject} · {row.issuer} · {new Date(row.linked * 1000).toLocaleString()}</p>
          </div>
          {edit && row.email.toLowerCase() !== email?.toLowerCase() && <Button variant="outline" size="sm" aria-haspopup="dialog"
            onClick={() => select(reviewLink(data, email, row.email))}>Unlink…</Button>}
        </li>)}</ul>
        {review && edit && <ConfirmChange title={(review.subject ? 'Link to ' : 'Unlink all company sign-ins for ') + review.email + '?'}
          action={review.subject ? 'Link account' : 'Unlink account'} close={() => select(undefined)}
          confirm={async () => {
            try {
              await changeLink(review);
              report(review.subject ? 'Company sign-in linked.' : 'Company sign-ins removed.');
              if (review.subject) form.current?.reset();
            } finally { read.reload(); }
          }}>
          {review.subject ? <p>Anyone who signs in as {review.subject} through {review.issuer} can open this account without its password. Verify the identity with the member first.</p>
            : <p>All their company sessions will end. If the provider created this account, the member may need a password reset before they can sign in again.</p>}
        </ConfirmChange>}
      </>;
    }}</HubPanel>
  </div>;
}
