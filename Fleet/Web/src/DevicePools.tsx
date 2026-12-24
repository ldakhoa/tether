import { useState } from 'react';
import { Button } from './components/ui/button.tsx';
import { Input } from './components/ui/input.tsx';
import { Choice } from './Filters.tsx';
import { ConfirmChange, HubPanel, useHubRead } from './HubPanel.tsx';
import { message } from './hubRequest.ts';
import { ConditionSummary, PoolConditions } from './PoolConditions.tsx';
import { editConditions, readConditions } from './poolConditions.ts';
import { applyRules, changeRule, describeFeatures, draftRule, featureNames, poolsRoute, previewRules, rulesRoute, toggleToken, tokenId, tokenName,
  type Policy, type Pool, type Rule, type Rules } from './poolRules.ts';

function PoolStatus() {
  const read = useHubRead<{ pools: Pool[] }>(poolsRoute, 0, 15000);
  return <HubPanel read={read} label="worker pools">{({ pools }) => pools.length ?
    <ul className="divide-y divide-separator">{pools.map(row =>
      <li key={row.host} className="flex flex-wrap items-center justify-between gap-2 py-3 wrap-anywhere">
        <div><strong>{row.host_name}</strong> · {row.connected ? row.mode ?? 'Unknown mode' : 'Offline'}
          <p className="text-xs text-secondary">{[row.draining && 'Paused', row.agents === false && 'No agents',
            row.total != null && row.free != null && row.free + ' of ' + row.total + ' free'].filter(Boolean).join(' · ')}</p>
        </div>
        <span>{row.queue.waiting} waiting{row.queue.oldest_seconds != null && ' · Oldest ' + row.queue.oldest_seconds + 's'}</span>
      </li>)}</ul> : <p className="fleet-empty">No worker pools.</p>}</HubPanel>;
}

const describe = (data: Policy, id: string) => data.macs.find(mac => mac.id === id)?.name ?? id;

function Summary({ row, data }: { row: Rule; data: Policy }) {
  const { mac, mode, tokens, allow, downloads, max_lease_seconds } = row;
  return <div className="min-w-0 flex-1 basis-44 wrap-anywhere">
    <strong>{describe(data, mac)}</strong> · {mode}
    <p className="text-xs text-secondary">{tokens.map(token => {
      const known = data.tokens.find(item => item.id === tokenId(token));
      return (known ? tokenName(known) : tokenId(token)) +
        (typeof token !== 'string' && token.max_held ? ' · Max ' + token.max_held : '');
    }).join(', ') || 'No device tokens'}</p>
    <p className="text-xs">Hold features · {describeFeatures(allow)}</p>
    <p className="text-xs">System downloads · {downloads === false ? 'Off' : 'Allowed if the hub and Mac agree'}</p>
    {max_lease_seconds != null && <p className="text-xs">Maximum hold · {max_lease_seconds} seconds</p>}
    <ConditionSummary rule={row} />
  </div>;
}

function GrantEditor({ data, initial, save, cancel }: {
  data: Policy; initial: Rule; save: (row: Rule) => void; cancel: () => void;
}) {
  const { mac, allow, max_lease_seconds } = initial;
  const [row, update] = useState(initial);
  const [inherit, setInherit] = useState(allow == null);
  const [selected, select] = useState(allow ?? []);
  const [lease, setLease] = useState(String(max_lease_seconds ?? ''));
  const [conditions, write] = useState(() => editConditions(initial));
  const [error, fail] = useState('');
  const missing = row.tokens.filter(token => !data.tokens.some(current => current.id === tokenId(token)));
  const choices = [...data.tokens, ...missing.map(token => ({ id: tokenId(token), name: 'Unavailable', person: null }))];
  return <div className="my-3 grid min-w-0 gap-3 border-y border-separator py-3 wrap-anywhere">
    <h3 className="font-medium">Rule for {describe(data, mac)}</h3>
    <Choice ariaLabel="Mac mode" value={row.mode} options={[
      { value: 'shared', label: 'Shared' }, { value: 'agents_only', label: 'Agents only' },
      { value: 'single_use', label: 'Single use' },
    ]} onValueChange={mode => { update({ ...row, mode }); fail(''); }} />
    <fieldset className="grid min-w-0 gap-2">
      <legend>Device tokens</legend>
      {!choices.length && <p className="text-secondary">No device tokens in this workspace.</p>}
      {choices.map(item => {
        const token = row.tokens.find(value => tokenId(value) === item.id);
        return <div key={item.id} className="flex flex-wrap items-center gap-2">
          <label className="flex min-w-0 flex-1 basis-44 items-center gap-2 text-xs">
            <input type="checkbox" checked={!!token} onChange={() => update(toggleToken(row, item.id))} />
            {tokenName(item)}
          </label>
          {token && <Input type="number" min="1" max="512" className="max-w-28" placeholder="No limit"
            aria-label={'Max held for ' + item.id} value={typeof token === 'string' ? '' : token.max_held ?? ''}
            onChange={event => {
              const value = event.target.value;
              update({ ...row, tokens: row.tokens.map(part => {
                if (tokenId(part) !== item.id) return part;
                if (!value) return item.id;
                return { ...typeof part === 'string' ? { id: part } : part, max_held: Number(value) };
              }) });
            }} />}
        </div>;
      })}
    </fieldset>
    <fieldset className="grid min-w-0 gap-2 text-xs">
      <legend className="mb-2 text-sm font-medium">Hold features</legend>
      <label className="flex items-center gap-2">
        <input type="checkbox" checked={inherit} onChange={event => setInherit(event.target.checked)} />
        Use the Mac’s permissions
      </label>
      {inherit ? <p className="text-secondary">Saving device versions still requires explicit permission. Turn off this option to choose features.</p> : <>
        <p className="text-secondary">The Mac must also allow each feature. Leave all unchecked to block them all.</p>
        <div className="grid min-w-0 gap-2 sm:grid-cols-2">
          {Array.from(new Set([...featureNames.keys(), ...(allow ?? [])])).map(key =>
            <label key={key} className="flex min-w-0 items-center gap-2">
              <input type="checkbox" checked={selected.includes(key)} onChange={event => select(
                event.target.checked ? [...selected, key] : selected.filter(item => item !== key))} />
              {featureNames.get(key) ?? key}
            </label>)}
        </div>
      </>}
      {(inherit || selected.includes('adb') || selected.includes('commands')) &&
        <p className="text-warning">Commands and adb can show or record a device even when live screen access is off.</p>}
      {!inherit && selected.includes('baselines') &&
        <p className="text-warning">Everyone with access to this pool can book a copy and read its saved app data.</p>}
    </fieldset>
    <label className="flex items-center gap-2 text-xs">
      <input type="checkbox" checked={row.downloads !== false}
        onChange={event => update({ ...row, downloads: event.target.checked })} />
      Allow system downloads when the hub and Mac permit them
    </label>
    <label className="grid min-w-0 gap-1">Maximum hold in seconds
      <Input inputMode="numeric" value={lease} placeholder="Use the hub limit"
        onChange={event => { setLease(event.target.value); fail(''); }} />
    </label>
    <PoolConditions draft={conditions} mode={row.mode} change={next => { write(next); fail(''); }} />
    {error && <p className="text-error" role="alert">{error}</p>}
    <div className="flex flex-wrap justify-end gap-2">
      <Button variant="outline" onClick={cancel}>Cancel</Button>
      <Button onClick={() => {
        try {
          const fields = readConditions(initial, conditions, row.mode);
          save(draftRule(row, fields, inherit ? undefined : selected, lease));
        } catch (error) { fail(message(error)); }
      }}>Keep in draft</Button>
    </div>
  </div>;
}

type Review = Awaited<ReturnType<typeof previewRules>>;

function ReviewRules({ plan, data }: { plan: Review; data: Policy }) {
  return <>
    {!data.configured && <p className="text-warning">The first rules close every Mac you did not include.</p>}
    {!plan.body.pools.length && <p className="text-error">No device token will reach any Mac. Only the hub computer can remove the rules file.</p>}
    <p>Holders keep their devices until their time ends. Waiting requests are checked again immediately. Renewals use the new limits.</p>
    {plan.result.losses.map((loss, i) => <p className="text-warning" key={i}>{loss}</p>)}
    {plan.result.problems.map((issue, i) => <p key={i}>{issue}</p>)}
    {plan.result.changes.map(change => <div className="grid gap-1 text-xs" key={change.host}>
      <strong>{change.name} · {change.mode.from ?? 'No rule'} → {change.mode.to ?? 'No rule'}</strong>
      {change.people && <p>{change.people}</p>}
      {change.alone_before && <p>Previously exclusive to {tokenName(change.alone_before)}</p>}
      <p>Gained ({change.gained_count}) · {change.gained.map(tokenName).join(', ') || 'None'}</p>
      <p>Lost ({change.lost_count}) · {change.lost.map(tokenName).join(', ') || 'None'}</p>
      <p>{[...change.settings, change.names_changed && 'Group names'].filter(Boolean).join(', ')}</p>
    </div>)}
    <strong>Rules after saving</strong>
    {plan.body.pools.map(row => <Summary key={row.mac} row={row} data={data} />)}
    <p>Macs in shared mode can also serve people. Commands and adb can give access to a shell and the device screen.</p>
    {plan.body.pools.some(row => row.allow?.includes('baselines')) &&
      <p className="text-warning">A saved version shares its app data with everyone who can book it.</p>}
    {Object.entries(plan.body.names).map(([name, ids]) =>
      <p key={name}>{name} · {ids.map(id => describe(data, id)).join(', ')}</p>)}
  </>;
}

function PoolEditor({ data, allowed, reload }: { data: Policy; allowed: boolean; reload: () => void }) {
  const [draft, write] = useState<{ rules: Rules; version: string }>();
  const [editing, edit] = useState<Rule>();
  const [selected, select] = useState('');
  const [group, name] = useState('');
  const [members, setMembers] = useState<string[]>([]);
  const [plan, review] = useState<Review>();
  const [error, fail] = useState('');
  const [notice, say] = useState('');
  const [busy, pending] = useState(false);
  const rules = draft?.rules ?? { pools: data.pools ?? [], names: data.names };
  const stale = draft && draft.version !== data.version;
  const writable = allowed && data.pools !== null && !data.refused;
  const choices = data.macs.filter(mac => mac.id && !rules.pools.some(row => row.mac === mac.id));
  function change(next: Rules) {
    write({ rules: next, version: draft?.version ?? data.version });
    fail('');
    say('');
    edit(undefined);
    select('');
    name('');
    setMembers([]);
  }
  function chooseGroup(key: string) {
    name(key);
    setMembers(Object.hasOwn(rules.names, key) ? rules.names[key] : []);
  }
  return <>
    {!data.configured && <p>All device tokens can currently reach eligible Macs. Adding rules closes access to every Mac you leave out.</p>}
    {data.refused && <p className="text-error" role="alert">{data.refused}</p>}
    {data.problems.map((item, i) => <p className="text-warning" key={i}>{item}</p>)}
    {data.macs.filter(mac => !mac.id).map(mac => <p key={mac.host}>{mac.name} needs a valid Mac token from an administrator.</p>)}
    {notice && <p role="status">{notice}</p>}
    {stale && <div role="alert" className="my-3">
      <p>The rules changed. Your draft is below. Compare the current rules before editing again.</p>
      {data.pools?.map(row => <Summary key={row.mac} row={row} data={data} />)}
      {Object.entries(data.names).map(([name, ids]) =>
        <p key={name} className="wrap-anywhere">{name} · {ids.map(id => describe(data, id)).join(', ')}</p>)}
      <Button variant="outline" onClick={() => write({ version: data.version, rules })}>Keep my draft over these rules</Button>
    </div>}
    <fieldset className="min-w-0" disabled={busy || !!stale}>
      <legend className="mt-2 font-medium">{draft ? 'Draft rules' : 'Current rules'}</legend>
      {!rules.pools.length && <p className="fleet-empty">{data.pools === null ? 'Rules unavailable.' : data.configured ? 'All Macs closed to device tokens.' : 'No rules.'}</p>}
      {rules.pools.map(row => <div key={row.mac} className="flex flex-wrap items-center gap-2 border-b border-separator py-3">
        <Summary data={data} row={row} />
        {writable && !editing && <>
          <Button variant="outline" aria-label={'Edit rule for ' + describe(data, row.mac)} onClick={() => {
            if (!draft) write({ rules, version: data.version });
            edit(row);
          }}>Edit</Button>
          <Button variant="outline" aria-label={'Remove rule for ' + describe(data, row.mac)}
            onClick={() => change(changeRule(rules, row.mac))}>Remove from draft</Button>
        </>}
      </div>)}
      {writable && !editing && choices.length > 0 && <div className="my-3 flex flex-wrap items-center gap-2">
        <Choice ariaLabel="Choose a Mac" value={selected || null} options={choices.map(mac => ({ value: mac.id!, label: mac.name }))}
          onValueChange={select} />
        <Button variant="outline" disabled={!selected} onClick={() => {
          const mac = choices.find(item => item.id === selected);
          if (!mac) return;
          if (!draft) write({ rules, version: data.version });
          edit({ mac: selected, mode: mac.mode ?? 'shared', tokens: [], allow: [], downloads: false });
        }}>Add rule</Button>
      </div>}
      {writable && editing && <GrantEditor initial={editing} data={data} cancel={() => edit(undefined)}
        save={row => change(changeRule(rules, row.mac, row))} />}
      <h3 className="mt-3 font-medium">Mac groups</h3>
      {!Object.keys(rules.names).length && <p className="text-xs text-secondary">No named groups.</p>}
      {Object.entries(rules.names).map(([key, ids]) => <div key={key} className="my-2 flex flex-wrap items-center gap-2 wrap-anywhere">
        <p>{key} · {ids.map(id => describe(data, id)).join(', ')}</p>
        {writable && !editing && <Button variant="outline" aria-label={'Edit group ' + key} onClick={() => chooseGroup(key)}>Edit group</Button>}
      </div>)}
      {writable && !editing && rules.pools.length > 0 && <div className="my-3 flex flex-wrap items-center gap-2">
        <Input className="max-w-44" aria-label="Group name" value={group} placeholder="Group name" maxLength={32}
          onChange={event => chooseGroup(event.target.value)} />
        {rules.pools.map(row => <label key={row.mac} className="flex items-center gap-1 text-xs wrap-anywhere">
          <input type="checkbox" checked={members.includes(row.mac)} onChange={event =>
            setMembers(event.target.checked ? [...members, row.mac] : members.filter(id => id !== row.mac))} />
          {describe(data, row.mac)}
        </label>)}
        <Button variant="outline" disabled={!/^[A-Za-z0-9._-]{1,32}$/.test(group) || !members.length && !Object.hasOwn(rules.names, group)}
          onClick={() => {
            const names = { ...rules.names, [group]: members };
            if (!members.length) delete names[group];
            change({ ...rules, names });
          }}>{!members.length && Object.hasOwn(rules.names, group) ? 'Remove group from draft' : 'Keep group in draft'}</Button>
      </div>}
    </fieldset>
    {error && <p role="alert" className="text-error">{error}</p>}
    {draft && <div className="my-3 flex flex-wrap justify-end gap-2">
      <Button variant="outline" disabled={busy} onClick={() => {
        write(undefined); edit(undefined); select(''); name(''); setMembers([]); fail('');
      }}>Discard draft</Button>
      {writable && <Button hub disabled={!!editing || !!stale || busy || !!group} aria-haspopup="dialog" onClick={async () => {
        pending(true);
        fail('');
        try { review(await previewRules(draft.version, rules)); }
        catch (error) { fail(message(error)); reload(); }
        finally { pending(false); }
      }}>{busy ? 'Checking…' : 'Review access'}</Button>}
    </div>}
    {plan && <ConfirmChange title="Replace device access rules?" action="Save rules" disabled={!writable || !!stale}
      close={() => review(undefined)} confirm={async () => {
        try {
          await applyRules(plan);
          say('Access rules saved.');
          write(undefined);
        } finally { reload(); }
      }}>
      {stale && <p role="alert">The rules changed. Review them again.</p>}
      <ReviewRules plan={plan} data={data} />
    </ConfirmChange>}
  </>;
}

export function DevicePools({ allowed }: { allowed: boolean }) {
  const read = useHubRead<Policy>(rulesRoute, 0);
  return <>
    <h2>Worker pools</h2>
    <PoolStatus />
    <div className="my-3 flex flex-wrap items-center justify-between gap-2">
      <h2>Device access</h2>
      <Button variant="outline" hub onClick={read.reload}>Refresh rules</Button>
    </div>
    <HubPanel read={read} label="device access">{data => <PoolEditor data={data} allowed={allowed} reload={read.reload} />}</HubPanel>
  </>;
}
