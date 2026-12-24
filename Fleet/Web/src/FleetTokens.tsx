import { useState } from 'react';
import { Button } from './components/ui/button.tsx';
import { Choice, SearchField } from './Filters.tsx';
import { ConfirmChange, HubPanel, useHubRead } from './HubPanel.tsx';
import { revokeReviewed, tokenMatches, type FleetToken } from './operationsHistory.ts';

function date(time: number | null, unknown: string) {
  return time == null ? unknown : new Date(time * 1000).toLocaleString();
}

function describe(token: FleetToken) {
  return [token.label, token.person_name, token.kind, token.id].join(' · ');
}

function TokenList({ revoked }: { revoked: (ids: string[]) => void }) {
  const read = useHubRead<{ tokens: FleetToken[] }>('/api/v1/admin/tokens', 0);
  const [words, search] = useState('');
  const [person, choose] = useState('');
  const [unused, filter] = useState('');
  const [review, select] = useState<FleetToken[]>([]);
  const [result, report] = useState('');
  return <>
    <HubPanel read={read} label="workspace tokens">{({ tokens }) => {
      const names = new Map(tokens.map(token => [token.person, token.person_name]));
      const rows = tokenMatches(tokens, words, person, unused, Date.now() / 1000);
      const bulk = rows.filter(token => !token.host && token.kind !== 'mac');
      return <>
        <div className="flex flex-wrap items-center gap-2 py-3">
          <SearchField value={words} onChange={search} compact shortcut={false} group="tokens"
            ariaLabel="Find a workspace token" placeholder="Name, kind or ID…" />
          <Choice value={person} onValueChange={choose} ariaLabel="Token owner" className="max-w-full"
            options={[{ value: '', label: 'All members' }, ...Array.from(names, ([value, label]) => ({ value, label }))]} />
          <Choice value={unused} onValueChange={filter} ariaLabel="Last token use" options={[
            { value: '', label: 'Any last use' }, { value: 'unknown', label: 'No recorded use' },
            ...[7, 30, 60, 90, 180, 365].map(days => ({ value: String(days), label: 'Last used ≥ ' + days + ' days ago' })),
          ]} />
          <Button hub variant="outline" onClick={read.reload}>Refresh tokens</Button>
        </div>
        <div className="flex flex-wrap items-center justify-between gap-2 pb-2 text-xs text-secondary">
          <span>{rows.length} of {tokens.length} · Revoke Mac tokens individually.</span>
          {bulk.length > 1 && <Button hub variant="outline" aria-haspopup="dialog"
            onClick={() => select(bulk)}>Review {bulk.length} non-Mac tokens…</Button>}
        </div>
        {result && <p role="status">{result}</p>}
        {!rows.length ? <p className="fleet-empty">{tokens.length ? 'No matching tokens.' : 'No workspace tokens.'}</p>
          : <ul className="divide-y divide-separator">
            {rows.map(token => <li key={token.id} className="flex flex-wrap items-center gap-2 py-3 wrap-anywhere">
              <div className="min-w-0 flex-1 basis-52">
                <p className="font-medium">{token.label} · {token.person_name}</p>
                <p className="text-xs text-secondary">{token.kind} · {token.id}</p>
                <p className="text-xs text-secondary">Created {date(token.created, 'at an unknown time')} · Last use {date(token.last_used, 'not recorded')} · {token.expires == null ? 'No expiration' : (token.expires <= Date.now() / 1000 ? 'Expired ' : 'Expires ') + date(token.expires, '')}</p>
              </div>
              <Button hub variant="outline" aria-haspopup="dialog" aria-label={'Revoke ' + describe(token)}
                onClick={() => select([token])}>Revoke…</Button>
            </li>)}
          </ul>}
      </>;
    }}</HubPanel>
    {review.length > 0 && <ConfirmChange title={review.length === 1 ? 'Revoke this token?' : 'Revoke ' + review.length + ' tokens?'}
      action="Revoke" close={() => { select([]); read.reload(); }} confirm={async () => {
        const ids = await revokeReviewed(review);
        report(ids.length + ' of ' + review.length + ' tokens revoked.');
        revoked(ids);
      }}>
      <ul tabIndex={0} className="max-h-48 overflow-y-auto text-xs" aria-label="Tokens to revoke">
        {review.map(token => <li key={token.id} className="py-1">{describe(token)}</li>)}
      </ul>
      <p>This ends active holds and connections for these tokens. You can’t undo this.</p>
      {review[0].host && <p className="text-error">The Mac “{review[0].label}” ({review[0].host}) will leave the fleet and its sessions will end.</p>}
    </ConfirmChange>}
  </>;
}

export function FleetTokens({ revoked }: { revoked: (ids: string[]) => void }) {
  const [open, toggle] = useState(false);
  return <div className="mt-5 border-t border-border pt-4">
    <Button variant="outline" aria-expanded={open} onClick={() => toggle(!open)}>Workspace tokens</Button>
    {open && <TokenList revoked={revoked} />}
  </div>;
}
