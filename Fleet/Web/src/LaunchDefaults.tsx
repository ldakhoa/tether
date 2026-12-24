import { useState } from 'react';
import { Button } from './components/ui/button.tsx';
import { Input } from './components/ui/input.tsx';
import { Choice } from './Filters.tsx';
import { ConfirmChange, HubPanel, useHubRead } from './HubPanel.tsx';
import { defaultsRoute, launchChanges, removeEntry, saveDefaults,
  type Defaults, type LaunchApp, type LaunchEdit } from './hubDestinations.ts';
import { message } from './hubRequest.ts';

const empty: LaunchEdit = { group: 'arguments', key: '', type: 'text', value: '' };

function LaunchEditor({ data, initial, cancel, saved, refresh }: {
  data: Defaults; initial?: LaunchApp; cancel: () => void; saved: () => void; refresh: () => void;
}) {
  const [app, name] = useState(initial?.app ?? '');
  const [rows, edit] = useState<LaunchEdit[]>(initial ? [] : [empty]);
  const [base, accept] = useState(data.version);
  const [version, review] = useState('');
  const [error, fail] = useState('');
  const current = data.apps.find(row => row.app === app.trim());
  const changed = base !== data.version;
  const conflict = !!current !== !!initial;
  function change(index: number, patch: Partial<LaunchEdit>) {
    edit(rows.map((row, i) => index === i ? { ...row, ...patch } : row));
    fail('');
  }
  return <div className="my-3 grid min-w-0 gap-3 border-y border-separator py-3">
    <label className="grid gap-1">Bundle or package ID
      <Input value={app} placeholder="com.example.notes" readOnly={!!initial} spellCheck={false}
        autoComplete="off" onChange={event => name(event.target.value)} />
    </label>
    {conflict && <p role="alert">{current ? 'This app already has defaults. Edit them below.' : 'The defaults for this app have been removed.'}</p>}
    {current && (['arguments', 'variables'] as const).map(group =>
      <div key={group} className="flex flex-wrap items-center gap-2 text-xs wrap-anywhere">
        <span>Existing {group}</span>
        {Array.from(new Set([...current[group], ...(group === 'variables' ? current.from_hub : [])])).map(key => {
          const local = group === 'variables' && current.from_hub.includes(key);
          return <Button key={key} variant="outline" className="h-auto max-w-full py-1 whitespace-normal wrap-anywhere"
            disabled={rows.some(row => row.key === key && row.group === group)}
            onClick={() => edit([...rows, { ...empty, key, group, type: local ? 'remove' : 'text' }])}>
            {local ? 'Remove ' + key + ' (hub)' : key}
          </Button>;
        })}
      </div>)}
    {rows.map((row, index) => {
      const local = row.group === 'variables' && current?.from_hub.includes(row.key.trim());
      return <div className="flex flex-wrap items-end gap-2" key={index}>
        <Choice ariaLabel={'Field ' + (index + 1)} value={row.group} options={[
          { value: 'arguments', label: 'Argument' }, { value: 'variables', label: 'Variable' },
        ]} onValueChange={group => change(index, { ...empty, group: group === 'variables' ? group : 'arguments' })} />
        <Input aria-label={'Name ' + (index + 1)} autoComplete="off" spellCheck={false} className="min-w-0 flex-1 basis-32"
          value={row.key} placeholder="Name" onChange={event => change(index, { key: event.target.value })} />
        <Choice ariaLabel={'Type ' + (index + 1)} value={row.type} options={[
          { value: 'text', label: 'Text', disabled: local },
          ...row.group === 'arguments' ? [{ value: 'number', label: 'Number' }, { value: 'boolean', label: 'Boolean' }] : [],
          { value: 'remove', label: 'Remove' },
        ]} onValueChange={type => change(index, { type: type as LaunchEdit['type'], value: type === 'boolean' ? 'true' : '' })} />
        {row.type === 'boolean' ? <Choice value={row.value} ariaLabel={'Value ' + (index + 1)}
          options={['true', 'false'].map(value => ({ value, label: value }))}
          onValueChange={value => change(index, { value })} />
          : row.type !== 'remove' && <Input type={row.type === 'number' ? 'number' : 'password'}
            className="min-w-0 flex-1 basis-32" autoComplete="new-password" aria-label={'Value ' + (index + 1)}
            value={row.value} placeholder="New value" onChange={event => change(index, { value: event.target.value })} />}
        <Button variant="ghost" aria-label={'Discard field ' + (index + 1)}
          onClick={() => edit(rows.filter((_, i) => index !== i))}>Discard</Button>
      </div>;
    })}
    <Button className="justify-self-start" variant="outline" onClick={() => edit([...rows, empty])}>Add field</Button>
    <p className="text-xs text-secondary">The hub shows names only. Fields you leave out stay unchanged. Variables from the hub can only be removed here.</p>
    {changed && <div role="alert">The defaults changed. Review the current names below before saving.
      <Button variant="outline" onClick={() => accept(data.version)}>I reviewed the changes</Button>
    </div>}
    {error && <p className="text-error" role="alert">{error}</p>}
    <div className="flex flex-wrap justify-end gap-2">
      <Button variant="outline" onClick={cancel}>Cancel</Button>
      <Button aria-haspopup="dialog" disabled={changed || conflict || !app.trim() || !rows.length} onClick={() => {
        try {
          launchChanges(current, rows);
          fail('');
          review(data.version);
        } catch (error) { fail(message(error)); }
      }}>Review defaults</Button>
    </div>
    {version && <ConfirmChange title={'Change launches of ' + app.trim() + '?'} action="Save defaults"
      disabled={changed || conflict} close={() => review('')} destructive={rows.some(row => row.type === 'remove')}
      confirm={async () => {
        try { await saveDefaults(version, app, current, rows); saved(); }
        catch (error) { refresh(); throw error; }
      }}>
      <p>These defaults apply to everyone starting with the next launch.</p>
      {rows.map(row => <p key={JSON.stringify([row.group, row.key])}>
        {row.group} · {row.key} · {row.type === 'remove' ? 'Remove' : row.value === '' ? 'Set empty text' : 'Set ' + row.type}
      </p>)}
    </ConfirmChange>}
  </div>;
}

export function LaunchDefaults({ allowed }: { allowed: boolean }) {
  const read = useHubRead<Defaults>(defaultsRoute, 0);
  const [edit, choose] = useState<LaunchApp | 'new'>();
  const [target, remove] = useState<{ app: string; version: string }>();
  const [notice, say] = useState('');
  return <>
    <div className="my-3 flex flex-wrap items-center justify-between gap-2">
      <h2>App launch defaults</h2>
      <Button variant="outline" hub onClick={read.reload}>Refresh defaults</Button>
    </div>
    {notice && <p role="status">{notice}</p>}
    <HubPanel read={read} label="launch defaults">{data => {
      const writable = allowed && !data.refused;
      return <>
        {data.refused && <p className="text-error" role="alert">{data.refused}</p>}
        {writable && !edit && <Button disabled={data.apps.length >= data.most_apps} onClick={() => choose('new')}>Add app</Button>}
        {edit && writable && <LaunchEditor initial={edit === 'new' ? undefined : edit} data={data}
          saved={() => { choose(undefined); read.reload(); say('Launch defaults saved.'); }}
          cancel={() => choose(undefined)} refresh={read.reload} />}
        {!data.apps.length && <p className="fleet-empty">No app launch defaults.</p>}
        {data.apps.map(row => <div key={row.app} className="grid gap-1 border-b border-separator py-3 wrap-anywhere">
          <strong>{row.app}</strong>
          <p>Arguments · {row.arguments.join(', ') || 'None'}</p>
          <p>Variables · {row.variables.join(', ') || 'None'}</p>
          {!!row.from_hub.length && <p>From the hub · {row.from_hub.join(', ')}</p>}
          {writable && !edit && <div className="mt-2 flex flex-wrap gap-2">
            <Button variant="outline" aria-label={'Edit ' + row.app} onClick={() => choose(row)}>Edit</Button>
            <Button variant="outline" aria-haspopup="dialog" aria-label={'Remove ' + row.app}
              onClick={() => remove({ app: row.app, version: data.version })}>Remove…</Button>
          </div>}
        </div>)}
        {target && <ConfirmChange title={'Remove defaults for ' + target.app + '?'} action="Remove defaults"
          disabled={!writable || target.version !== data.version} close={() => { remove(undefined); read.reload(); }}
          confirm={async () => {
            await removeEntry(defaultsRoute, target.app, target.version);
            say('Launch defaults removed.');
          }}>
          <p>Everyone’s next launch will lose these arguments and variables.</p>
          {target.version !== data.version && <p role="alert">Defaults changed. Review them first.</p>}
        </ConfirmChange>}
      </>;
    }}</HubPanel>
  </>;
}
