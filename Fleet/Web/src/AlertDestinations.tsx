import { useState } from 'react';
import { Button } from './components/ui/button.tsx';
import { Input } from './components/ui/input.tsx';
import { Choice } from './Filters.tsx';
import { ConfirmChange, HubPanel, useHubRead } from './HubPanel.tsx';
import { alertChanges, alertsRoute, removeEntry, saveAlert, testAlert,
  type AlertDraft, type Alerts, type Destination } from './hubDestinations.ts';
import { message } from './hubRequest.ts';

function AlertEditor({ before, data, cancel, saved, refresh }: {
  before?: Destination; data: Alerts; cancel: () => void; saved: () => void; refresh: () => void;
}) {
  const [name, rename] = useState(before?.name ?? '');
  const [type, choose] = useState<Destination['type']>(before?.type ?? 'webhook');
  const [url, address] = useState('');
  const [secret, sign] = useState<string | null>('');
  const [events, include] = useState(before?.events ?? []);
  const [error, fail] = useState('');
  const [draft, review] = useState<{ version: string; value: AlertDraft }>();
  const [original, accept] = useState(data.version);
  const changed = original !== data.version;
  const current = data.destinations.find(item => item.name === name.trim());
  const locked = !!before && !current || !before && !!current;
  const local = current?.secret === 'local_only';
  return <div className="my-2 grid min-w-0 gap-3 border-y border-separator py-4">
    <h3 className="font-medium">{before ? 'Edit ' + before.name : 'New destination'}</h3>
    <label className="grid gap-1">Name
      <Input autoComplete="off" value={name} readOnly={!!before} onChange={event => rename(event.target.value)} />
    </label>
    <Choice ariaLabel="Destination type" value={type} disabled={local || current?.private}
      options={[{ value: 'webhook', label: 'Webhook' }, { value: 'slack', label: 'Slack' }]}
      onValueChange={value => { choose(value === 'slack' ? 'slack' : 'webhook'); address(''); sign(''); }} />
    {current?.private ? <p>Change the private address on the hub computer.</p> : <label className="grid gap-1">
      HTTPS address
      <Input type="password" autoComplete="new-password" value={url} onChange={event => address(event.target.value)}
        placeholder={current?.type === type ? 'Set. Enter a replacement to change it.' : 'https://…'} />
    </label>}
    {type === 'webhook' && (local ? <p>Signing secret managed on the hub computer.</p> : <>
      <label className="grid gap-1">Signing secret (optional)
        <Input type="password" disabled={secret === null} autoComplete="new-password" value={secret ?? ''}
          placeholder={current?.secret === 'set' ? 'Set. Enter a replacement to change it.' : 'Not set'}
          onChange={event => sign(event.target.value)} />
      </label>
      {current?.secret === 'set' && <label className="flex items-center gap-2">
        <input type="checkbox" checked={secret === null} onChange={event => sign(event.target.checked ? null : '')} />
        Remove signing secret
      </label>}
    </>)}
    <fieldset className="flex min-w-0 flex-wrap gap-2">
      <legend className="mb-1">Alerts to send</legend>
      <Button variant="outline" onClick={() => include(data.events.map(event => event.name))}>Select all alerts</Button>
      {data.events.map(row => <label key={row.name} className="flex items-center gap-1 text-xs wrap-anywhere">
        <input type="checkbox" checked={events.includes(row.name)} onChange={event =>
          include(event.target.checked ? [...events, row.name] : events.filter(name => name !== row.name))} />
        {row.name}{row.lasting && ' (until resolved)'}
      </label>)}
    </fieldset>
    {locked && <p role="alert">{before ? 'This destination was removed.' : 'That name is already in use.'}</p>}
    {changed && <div role="alert">Destinations changed. Compare the current list below with your draft.
      <Button variant="outline" onClick={() => accept(data.version)}>I reviewed the list</Button>
    </div>}
    {error && <p className="text-error" role="alert">{error}</p>}
    <div className="flex flex-wrap justify-end gap-2">
      <Button variant="outline" onClick={cancel}>Cancel</Button>
      <Button disabled={changed || locked} aria-haspopup="dialog" onClick={() => {
        const value = { name, type, events, url, secret };
        try {
          alertChanges(current, value);
          fail('');
          review({ version: data.version, value });
        } catch (error) { fail(message(error)); }
      }}>Review destination</Button>
    </div>
    {draft && <ConfirmChange title={'Save ' + name.trim() + '?'} action="Save destination" destructive={false}
      disabled={changed || locked} close={() => review(undefined)}
      confirm={async () => {
        try { await saveAlert(draft.version, current, draft.value); saved(); }
        catch (error) { refresh(); throw error; }
      }}>
      <p>The hub will send these fleet alerts to {type === 'slack' ? 'Slack' : 'a webhook'}{url && ' at the new address'}.</p>
      <p>{events.join(', ')}</p>
      {(secret === null || current?.secret === 'set' && type === 'slack') && <p>The signing secret will be removed.</p>}
    </ConfirmChange>}
  </div>;
}

export function AlertDestinations({ allowed }: { allowed: boolean }) {
  const read = useHubRead<Alerts>(alertsRoute, 0);
  const [edit, choose] = useState<Destination | 'new'>();
  const [request, review] = useState<{ name: string; version: string; test: boolean }>();
  const [notice, say] = useState('');
  return <>
    <div className="my-3 flex flex-wrap items-center justify-between gap-2">
      <h2>Alert destinations</h2>
      <Button hub variant="outline" onClick={read.reload}>Refresh alerts</Button>
    </div>
    {notice && <p role="status">{notice}</p>}
    <HubPanel read={read} label="alert destinations">{data => {
      const writable = allowed && !data.refused;
      return <>
        {data.refused && <p role="alert" className="text-error">{data.refused}</p>}
        {writable && !edit && <Button disabled={data.destinations.length >= data.most}
          onClick={() => choose('new')}>Add destination</Button>}
        {edit && writable && <AlertEditor data={data} before={edit === 'new' ? undefined : edit}
          cancel={() => choose(undefined)} refresh={read.reload} saved={() => {
            choose(undefined); say('Destination saved.'); read.reload();
          }} />}
        {!data.destinations.length && <p className="fleet-empty">No alert destinations.</p>}
        {data.destinations.map(row => <div key={row.name} className="grid gap-2 border-b border-separator py-3 wrap-anywhere">
          <p><strong>{row.name}</strong> · {row.type} · {row.state}</p>
          <p className="text-xs text-secondary">{row.events.join(', ')} · {row.private ? 'Private address' : 'Public address'}
            {row.type === 'webhook' && ' · Signing secret ' + (row.secret === 'local_only' ? 'on hub computer' : row.secret)}</p>
          {row.last_delivered && <p>Delivered {new Date(row.last_delivered * 1000).toLocaleString()}</p>}
          {row.last_error && <p className="text-error">{new Date(row.last_error.at * 1000).toLocaleString()} · {row.last_error.reason}</p>}
          {writable && !edit && <div className="flex flex-wrap gap-2">
            <Button variant="outline" aria-label={'Edit ' + row.name} onClick={() => choose(row)}>Edit</Button>
            {['Test', 'Remove'].map(action => <Button key={action} variant="outline" aria-haspopup="dialog"
              aria-label={action + ' ' + row.name} onClick={() =>
                review({ name: row.name, test: action === 'Test', version: data.version })}>{action}…</Button>)}
          </div>}
        </div>)}
        {request && <ConfirmChange title={(request.test ? 'Send a test to ' : 'Remove ') + request.name + '?'}
          destructive={!request.test} action={request.test ? 'Send test' : 'Remove destination'}
          disabled={!writable || request.version !== data.version}
          close={() => { review(undefined); read.reload(); }}
          confirm={async () => {
            if (request.test) say((await testAlert(request.name)).message);
            else {
              await removeEntry(alertsRoute, request.name, request.version);
              say('Destination removed.');
            }
          }}>
          <p>{request.test ? 'This sends a real message to the configured destination.' : 'The destination will stop receiving fleet alerts.'}</p>
          {request.version !== data.version && <p role="alert">The destination list changed. Review the current one first.</p>}
        </ConfirmChange>}
      </>;
    }}</HubPanel>
  </>;
}
