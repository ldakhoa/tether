import { useState } from 'react';
import { createPortal } from 'react-dom';
import { Button } from './components/ui/button.tsx';
import { ConfirmChange } from './HubPanel.tsx';
import type { SettingsView } from './dashboard.ts';

type Review = NonNullable<SettingsView['addressReview']>;

export function EmailChanges({ review }: { review: Review }) {
  const [choice, select] = useState<{ request: Review['items'][number]; approve: boolean }>();
  const [notice, report] = useState('');
  const target = document.getElementById('address-requests');
  if (!target) return null;
  return createPortal(<section aria-labelledby="addresses-title">
    <h2 id="addresses-title">Email changes</h2>
    {!review.items.length && <p className="detail">No email changes need review.</p>}
    <ul>{review.items.map(request => <li key={request.id} className="flex flex-wrap gap-2">
      <div className="min-w-0 flex-1 basis-48 wrap-anywhere">{request.name}
        <p className="detail">{request.from} → {request.email}</p>
        <p className="detail">Expires {new Date(request.expires * 1000).toLocaleString()}</p>
      </div>
      {request.person === review.owner ? <p className="detail">Another administrator must decide.</p> : <>
        <Button size="sm" variant="outline" aria-haspopup="dialog" onClick={() => select({ request, approve: false })}>Decline…</Button>
        <Button size="sm" variant="outline" aria-haspopup="dialog" onClick={() => select({ request, approve: true })}>Approve…</Button>
      </>}
    </li>)}</ul>
    <p role="status" className="detail">{notice}</p>
    {choice && <ConfirmChange title={(choice.approve ? 'Approve' : 'Decline') + ' the address change for ' + choice.request.name + '?'}
      action={choice.approve ? 'Approve change' : 'Decline change'} close={() => select(undefined)}
      confirm={async () => report(await review.save({ action: choice.approve ? 'approve_email_change' : 'refuse_email_change', id: choice.request.id }))}>
      <p>{choice.request.from} → {choice.request.email}</p>
      {choice.approve && <p>Verify this mailbox with the member first. It can receive their password resets.
        Other browsers will sign out and unused invitation and reset links will expire.</p>}
    </ConfirmChange>}
  </section>, target);
}
