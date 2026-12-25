import { HubPanel, useHubRead } from './HubPanel.tsx';
import { deliveryStatus, type Delivery } from './hubCondition.ts';
import { Plus, Webhook } from 'lucide-react';
import { useEffect, useLayoutEffect, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import { Badge } from './components/ui/badge.tsx';
import { useNoAnswerCleared } from './hubHooks.ts';
import { Button } from './components/ui/button.tsx';
import { Input } from './components/ui/input.tsx';
import { Choice, SearchField } from './Filters.tsx';
import { filterHooks, hookChanges, hookError, reviewEntry, type HookFields, type HookSettings, type ReviewHook } from './hookSettings.ts';

const delivery = [{ value: 'enabled', label: 'Enabled' }, { value: 'paused', label: 'Paused' }];
const filters = [{ value: '', label: 'All webhooks' }, ...delivery,
  { value: 'signed', label: 'Signed' }, { value: 'unsigned', label: 'Unsigned' }];
const date = new Intl.DateTimeFormat(undefined, { dateStyle: 'medium' });

function Editor({ hook, saving, cancel, save }: {
  hook: ReviewHook | null; saving: boolean; cancel: () => void; save: (fields: HookFields) => void;
}) {
  const input = useRef<HTMLInputElement>(null);
  const [url, setUrl] = useState(hook?.url ?? '');
  const [enabled, setEnabled] = useState(hook?.enabled ?? true);
  const [signing, setSigning] = useState('keep');
  const [secret, setSecret] = useState('');
  const fields = hookChanges(hook, url, enabled, signing, secret);
  const error = hookError(fields);
  useLayoutEffect(() => input.current?.focus(), []);
  return <form className="min-w-0 basis-full border-t border-border py-3" aria-label={hook ? 'Edit webhook' : 'New webhook'}
    onKeyDown={event => { if (event.key === 'Escape' && !event.nativeEvent.isComposing && !saving) cancel(); }}
    onSubmit={event => {
      event.preventDefault();
      if (!error && !saving && Object.keys(fields).length) save(fields);
    }}>
    <label>Destination
      <Input ref={input} type="url" required autoComplete="off" spellCheck={false} value={url} disabled={saving}
        placeholder="https://hooks.example.com/reviews" onChange={event => setUrl(event.target.value)} />
    </label>
    <div className="flex flex-wrap gap-3">
      <label className="flex-1 basis-32">Delivery
        <Choice ariaLabel="Delivery" options={delivery} value={enabled ? 'enabled' : 'paused'} disabled={saving}
          onValueChange={value => setEnabled(value === 'enabled')} />
      </label>
      <label className="flex-1 basis-44">Signing
        <Choice ariaLabel="Signing" value={signing} disabled={saving} options={[
          { value: 'keep', label: hook?.has_secret ? 'Keep existing secret' : 'Unsigned' },
          { value: 'set', label: hook?.has_secret ? 'Replace secret' : 'Add secret' },
          ...(hook?.has_secret ? [{ value: 'remove', label: 'Remove secret' }] : []),
        ]} onValueChange={value => { setSigning(value); setSecret(''); }} />
      </label>
    </div>
    {signing === 'set' && <label>Signing secret
      <Input type="password" autoComplete="new-password" required disabled={saving} value={secret} onChange={event => setSecret(event.target.value)} />
    </label>}
    {signing === 'remove' && <p className="text-xs text-warning" role="status">Future notifications will be unsigned. The existing secret cannot be recovered.</p>}
    {hook?.enabled && (fields.enabled === false || fields.url !== undefined || signing !== 'keep') &&
      <p className="text-xs text-warning" role="status">Saving this change cancels pending deliveries. Requests already in flight may still arrive.</p>}
    {error && (url || hook) && <p className="text-xs text-error" role="status">{error}</p>}
    <div className="flex flex-wrap justify-end gap-2">
      <Button variant="outline" disabled={saving} onClick={cancel}>Cancel</Button>
      <Button type="submit" disabled={saving || !!error || !Object.keys(fields).length}>{hook ? 'Save changes' : 'Add webhook'}</Button>
    </div>
  </form>;
}

type Action = { kind: 'edit' | 'pause' | 'delete'; id: number } | { kind: 'create' };

function DestinationDraft({ approved }: { approved: string[] }) {
  const [address, change] = useState('');
  const entry = reviewEntry(address, approved);
  return <div className="mt-3 grid min-w-0 gap-2">
    <label>Check a public destination
      <Input value={address} autoComplete="off" spellCheck={false} inputMode="url" aria-describedby="destination-help"
        aria-invalid={!!entry.error} placeholder="https://hooks.example.com/reviews"
        onChange={event => change(event.target.value)} />
    </label>
    <p className="detail" id="destination-help">This browser checks the format without contacting the address. Keep secrets out of the URL.
      An approved endpoint can receive review results for every app.</p>
    <div role="status">
      {entry.error && <p className="text-error">{entry.error}</p>}
      {entry.json && <p>{approved.length ? 'Add this entry to the existing JSON array on the hub computer. Keep the other entries intact.'
        : 'For a new file, use this JSON array on the hub computer.'}</p>}
    </div>
    {entry.json && <>
      <code className="select-all">{entry.json}</code>
      <p className="detail">The operator must approve the change and restart the hub before you register the webhook.</p>
    </>}
  </div>;
}

function ApprovedDestinations() {
  const read = useHubRead<Delivery>('/api/account/delivery', 0);
  const [open, toggle] = useState(false);
  return <HubPanel read={read} label="approved destinations">{info => <details className="my-3 text-sm wrap-anywhere"
    onToggle={event => toggle(event.currentTarget.open)}>
    <summary className="cursor-pointer font-medium">{deliveryStatus(info).hooks}</summary>
    {info.approved.length > 0 && <ul aria-label="Approved review destinations">
      {info.approved.map(address => <li key={address}><code className="select-all">{address}</code></li>)}
    </ul>}
    <p className="detail">To change this list, edit <code>review-hooks.json</code> on the hub computer and restart the hub.</p>
    {open && <DestinationDraft approved={info.approved} />}
  </details>}</HubPanel>;
}

export function Webhooks({ request, admin }: Pick<HookSettings, 'request'> & { admin: boolean }) {
  const [items, setItems] = useState<ReviewHook[] | null>(null);
  const [retry, setRetry] = useState(0);
  const [query, setQuery] = useState('');
  const [filter, setFilter] = useState('');
  const [action, setAction] = useState<Action | null>(null);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState('');
  useNoAnswerCleared(error, setError, items ? undefined : () => setRetry(value => value + 1));
  const heading = useRef<HTMLHeadingElement>(null);
  const trigger = useRef<HTMLButtonElement | null>(null);
  useEffect(() => {
    let current = true;
    request('GET').then(list => { if (current) setItems(list); }, reason => { if (current) setError(reason.message); });
    return () => { current = false; };
  }, [request, retry]);
  const container = document.getElementById('hook-controls');
  if (!container) return null;
  const visible = filterHooks(items ?? [], query, filter);
  const busy = !!action || saving;
  function start(button: HTMLButtonElement, next: Action) {
    trigger.current = button;
    setAction(next);
    setError('');
  }
  function close() {
    setAction(null);
    setError('');
    requestAnimationFrame(() => {
      const button = trigger.current;
      if (heading.current) (button?.isConnected && !button.disabled ? button : heading.current).focus();
    });
  }
  async function change(button: HTMLButtonElement | null, id?: number, fields?: HookFields) {
    if (saving || !items) return;
    if (button) trigger.current = button;
    setSaving(true);
    setError('');
    try {
      if (fields) {
        const saved = await request(id === undefined ? 'POST' : 'PATCH', id, fields);
        setItems(id === undefined ? [saved, ...items] : items.map(item => item.id === id ? saved : item));
        if (id === undefined) { setQuery(''); setFilter(''); }
      } else if (id !== undefined) {
        await request('DELETE', id);
        setItems(items.filter(item => item.id !== id));
      }
      close();
    } catch (reason) { setError(reason instanceof Error ? reason.message : 'Could not update webhook.'); }
    finally { setSaving(false); }
  }
  const failure = error && <p className="basis-full text-sm text-error" role="alert">{error}</p>;
  return createPortal(<section aria-labelledby="hooks-title">
    <div className="flex flex-wrap items-center justify-between gap-2">
      <h2 id="hooks-title" ref={heading} tabIndex={-1}>Review webhooks <span className="text-secondary">{items?.length}</span></h2>
      <Button disabled={busy || !items || items.length >= 32} onClick={event => start(event.currentTarget, { kind: 'create' })}>
        <Plus size={14} aria-hidden />New webhook
      </Button>
    </div>
    <p className="detail">Send Done and Rejected reviews from every app to a service. The hub operator must approve the exact HTTPS address first.</p>
    {admin && <ApprovedDestinations />}
    {items && items.length >= 32 && <p role="status">Remove a webhook before adding another.</p>}
    {!items && (error ? <Button variant="outline" onClick={() => { setError(''); setRetry(retry + 1); }}>Retry</Button>
      : <p role="status">Loading webhooks…</p>)}
    {action?.kind === 'create' && <Editor hook={null} saving={saving} cancel={close} save={fields => change(null, undefined, fields)} />}
    {(!action || action.kind === 'create') && failure}
    {!!items?.length && <fieldset disabled={busy} className="mt-4 flex min-w-0 flex-wrap gap-2">
      <SearchField group="hooks" ariaLabel="Find a webhook" placeholder="Filter by destination…" className="basis-44" value={query} onChange={setQuery} />
      <Choice ariaLabel="Webhook status" options={filters} value={filter} onValueChange={setFilter} />
    </fieldset>}
    <ul aria-label="Webhooks">{visible.map(item => {
      const active = action && action.kind !== 'create' && action.id === item.id ? action.kind : null;
      return <li key={item.id} onKeyDown={event => { if (active && active !== 'edit' && event.key === 'Escape' && !saving) close(); }}>
        <Webhook size={16} aria-hidden />
        <div className="min-w-0 flex-1 basis-48">
          <strong className="font-medium">{item.url}</strong>
          <div className="mt-1 flex flex-wrap items-center gap-2 text-xs text-secondary">
            <Badge className={item.enabled ? 'text-success' : ''}>{item.enabled ? 'Enabled' : 'Paused'}</Badge>
            {item.has_secret ? 'Signed' : 'Unsigned'} · Added {date.format(item.created_at * 1000)}
          </div>
        </div>
        <div className="flex flex-wrap gap-1">
          <Button size="sm" variant="ghost" disabled={busy} onClick={event => item.enabled
            ? start(event.currentTarget, { kind: 'pause', id: item.id }) : change(event.currentTarget, item.id, { enabled: true })}>
            {item.enabled ? 'Pause…' : 'Resume'}
          </Button>
          <Button size="sm" variant="outline" disabled={busy} onClick={event => start(event.currentTarget, { kind: 'edit', id: item.id })}>Edit</Button>
          <Button size="sm" variant="ghost" disabled={busy} onClick={event => start(event.currentTarget, { kind: 'delete', id: item.id })}>Delete…</Button>
        </div>
        {active === 'edit' && <Editor hook={item} saving={saving} cancel={close} save={fields => change(null, item.id, fields)} />}
        {(active === 'delete' || active === 'pause') && <div className="flex basis-full flex-wrap items-center justify-end gap-2">
          <p role="status" className="flex-1 basis-40 text-xs">
            {active === 'delete' ? 'Delete this webhook permanently?' : 'Pause notifications?'} Pending deliveries will be canceled. Requests already in flight may still arrive.
          </p>
          <Button size="sm" variant="outline" autoFocus disabled={saving} onClick={close}>Cancel</Button>
          <Button size="sm" variant="outline" className={active === 'delete' ? 'text-error' : ''} disabled={saving}
            onClick={() => change(null, item.id, active === 'pause' ? { enabled: false } : undefined)}>
            {active === 'delete' ? 'Delete webhook' : 'Pause webhook'}
          </Button>
        </div>}
        {active && failure}
      </li>;
    })}</ul>
    {items && !visible.length && !action && <p role="status" className="py-5 text-center text-secondary">
      {items.length ? 'No matching webhooks' : 'No review webhooks yet.'}
    </p>}
  </section>, container);
}
