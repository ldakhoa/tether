import { MemberPicture } from './MemberPicture.tsx';
import { Ellipsis, KeyRound, UserMinus } from 'lucide-react';
import { useLayoutEffect, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import { Button } from './components/ui/button.tsx';
import { Switch } from './components/ui/switch.tsx';
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuTrigger } from './components/ui/dropdown-menu.tsx';
import { Choice, SearchField } from './Filters.tsx';
import { filterMembers, memberFocusOrder, roleName, type MemberAction, type TeamMember } from './dashboard.ts';

const roles = ['admin', 'developer', 'qa', 'viewer'].map(value => ({ value, label: roleName(value) }));
type Change = { member: TeamMember; action: MemberAction; role?: string };

function ConfirmChange({ change, cancel, confirm }: {
  change: Change; cancel: () => void; confirm: (button: HTMLButtonElement, emailLink: boolean) => void;
}) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [emailLink, setEmailLink] = useState(false);
  useLayoutEffect(() => {
    const sheet = dialog.current!;
    sheet.showModal();
    return () => sheet.close();
  }, []);
  const { member, action, role } = change;
  const title = action === 'remove' ? `Remove ${member.name} from the team?` : action === 'reset'
    ? `Create a reset link for ${member.name}?` : `Change ${member.name} from ${roleName(member.role)} to ${roleName(role)}?`;
  const impact = action === 'remove' ? 'They will lose access immediately. Their sessions will end and their tokens will be revoked.'
    : action === 'reset' ? 'This replaces any previous reset link. The new link expires in two hours. Using it signs them out and revokes all their tokens.'
    : 'Their open connections will close and any pending password reset will expire.';
  return <dialog ref={dialog} aria-labelledby="member-change" aria-describedby="member-impact" onCancel={cancel}
    className="w-[min(420px,92vw)] border border-border p-5 text-foreground wrap-anywhere">
    <h2 id="member-change" className="font-semibold">{title}</h2>
    <p className="mt-1 text-xs text-secondary">{member.email}</p>
    <p id="member-impact" className="mt-3">{impact}
      {member.role === 'admin' && action !== 'reset' && ' Invitations and reset links they issued will stop working.'}
      {action === 'role' && role === 'admin' && ' They will be able to manage members and reset passwords.'}
    </p>
    {action === 'reset' && member.emailDelivery && <label className="email-option mt-3">
      Email reset link<Switch aria-label="Email reset link" checked={emailLink} onCheckedChange={setEmailLink} />
    </label>}
    <div className="mt-5 flex flex-wrap justify-end gap-2">
      <Button variant="outline" onClick={cancel}>Cancel</Button>
      <Button className={action === 'remove' ? 'bg-destructive text-white hover:bg-destructive/90' : undefined}
        onClick={event => confirm(event.currentTarget, emailLink)}>
        {action === 'remove' ? 'Remove member' : action === 'reset' ? 'Create reset link' : 'Change role'}
      </Button>
    </div>
  </dialog>;
}

export function Members({ members }: { members: TeamMember[] }) {
  const [query, setQuery] = useState('');
  const [change, setChange] = useState<Change | null>(null);
  const [pending, setPending] = useState(false);
  const [failure, setFailure] = useState<{ id: string; message: string } | null>(null);
  const feedback = useRef<HTMLParagraphElement>(null);
  const list = document.getElementById('members');
  const filter = document.getElementById('member-filter');
  const returnTo = useRef<{ ids: string[]; control: 'select' | 'button' } | null>(null);
  const current = change && members.includes(change.member) ? change : null;
  useLayoutEffect(() => {
    if (current || pending || !returnTo.current || !list) return;
    const destination = returnTo.current;
    function restore() {
      returnTo.current = null;
      if (document.activeElement !== document.body || document.querySelector('dialog[open]') || !list?.getClientRects().length) return;
      const rows = new Map(Array.from(list.querySelectorAll<HTMLElement>('[data-member]'), row => [row.dataset.member, row]));
      for (const id of destination.ids) {
        const control = rows.get(id)?.querySelector<HTMLButtonElement | HTMLSelectElement>(destination.control);
        if (control && !control.disabled) {
          control.focus();
          return;
        }
      }
      filter?.querySelector('input')?.focus();
    }
    const secret = document.querySelector('#secret[open]');
    if (!secret) return restore();
    secret.addEventListener('close', restore, { once: true });
    return () => secret.removeEventListener('close', restore);
  }, [current, pending, list, filter]);
  useLayoutEffect(() => {
    if (failure && !pending) feedback.current?.scrollIntoView({ block: 'nearest' });
  }, [failure, pending]);
  if (!list || !filter) return null;
  const visible = filterMembers(members, query);
  const alert = failure && <p ref={feedback} role="alert" className="basis-full scroll-my-3 wrap-anywhere text-xs text-error">
    {failure.message}
  </p>;
  function begin(next: Change) {
    setFailure(null);
    returnTo.current = { ids: memberFocusOrder(visible, next.member.id), control: next.action === 'role' ? 'select' : 'button' };
    setChange(next);
  }
  async function confirm(control: HTMLButtonElement, emailLink: boolean) {
    if (!change?.member.change || pending) return;
    setChange(null);
    setPending(true);
    try {
      await change.member.change(control, change.action, change.role, emailLink,
        message => setFailure({ id: change.member.id, message }));
    } finally { setPending(false); }
  }
  return <>
    {createPortal(<div className="my-2 flex items-center gap-3">
      <SearchField value={query} ariaLabel="Find a member" placeholder="Filter by name, email or role…" onChange={setQuery} group="members" />
      <span className="text-xs tabular-nums text-muted-foreground" role="status">{visible.length} of {members.length}</span>
    </div>, filter)}
    {createPortal(<>
      {failure && !visible.some(member => member.id === failure.id) && <li>{alert}</li>}
      {visible.map(member => <li key={member.id} data-member={member.id}>
        <MemberPicture name={member.name} picture={member.picture} />
        <div className="min-w-0 flex-1 basis-52">
          <div className="font-medium">{member.name}</div>
          <div className="detail">{member.email} · Joined {member.joined}</div>
        </div>
        {!member.change ? <span className="text-xs text-secondary">Admin · You</span> : <div className="actions">
          <Choice value={member.role} options={roles} disabled={pending} ariaLabel={`Role for ${member.name}`}
            onValueChange={role => begin({ member, action: 'role', role })} />
          <DropdownMenu modal={false}>
            <DropdownMenuTrigger disabled={pending} render={<Button variant="ghost" size="icon-sm" aria-label={`Actions for ${member.email}`} />}>
              <Ellipsis size={16} aria-hidden />
            </DropdownMenuTrigger>
            <DropdownMenuContent>
              <DropdownMenuItem onClick={() => begin({ member, action: 'reset' })}><KeyRound size={14} aria-hidden />Reset password…</DropdownMenuItem>
              <DropdownMenuItem onClick={() => begin({ member, action: 'remove' })}><UserMinus size={14} aria-hidden /><span className="text-error">Remove member…</span></DropdownMenuItem>
            </DropdownMenuContent>
          </DropdownMenu>
        </div>}
        {failure?.id === member.id && alert}
      </li>)}
      {!visible.length && <li className="text-secondary">No matching members</li>}
    </>, list)}
    {current && <ConfirmChange change={current} cancel={() => setChange(null)} confirm={confirm} />}
  </>;
}
