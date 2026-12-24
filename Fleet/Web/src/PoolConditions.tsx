import { Button } from './components/ui/button.tsx';
import { Input } from './components/ui/input.tsx';
import type { ConditionDraft, Conditions, DeviceProfile } from './poolConditions.ts';

export function ConditionSummary({ rule }: { rule: Conditions }) {
  const ports = rule.limits?.ports;
  return <div className="text-xs">
    {!!rule.tags?.length && <p>Required tags · {rule.tags.join(', ')}</p>}
    {ports && <p>Device ports · {ports.join(', ') || 'All blocked'}</p>}
    {!!rule.lab_phones?.length && <p>Lab phones · {rule.lab_phones.join(', ')}</p>}
    {rule.profiles?.map(profile => <div key={profile.session_id} className="mt-1">
      <p>{profile.model} · {profile.os_version} · {profile.traits}</p>
      <code>{profile.session_id}</code>
      {profile.disposable_qa && <p className="text-warning">A clean start may erase this virtual device.</p>}
    </div>)}
  </div>;
}

export function PoolConditions({ draft, mode, change }: {
  draft: ConditionDraft; mode: string; change: (draft: ConditionDraft) => void;
}) {
  function update(index: number, patch: Partial<DeviceProfile>) {
    change({ ...draft, profiles: draft.profiles.map((row, i) => i === index ? { ...row, ...patch } : row) });
  }
  return <>
    <label className="grid min-w-0 gap-1">Required device tags
      <Input autoCapitalize="off" spellCheck={false} value={draft.tags} placeholder="qa, nightly"
        onChange={event => change({ ...draft, tags: event.target.value })} />
      <span className="text-xs text-secondary">Only devices with every listed tag can be booked.</span>
    </label>
    <label className="flex items-center gap-2">
      <input type="checkbox" checked={draft.restricted} onChange={event =>
        change({ ...draft, restricted: event.target.checked })} />
      Restrict device ports
    </label>
    {draft.restricted && <label className="grid min-w-0 gap-1">Allowed ports and ranges
      <Input value={draft.ports} placeholder="8081, 3000-3999" onChange={event =>
        change({ ...draft, ports: event.target.value })} />
      <span className="text-xs text-secondary">{draft.ports.trim()
        ? 'The Mac must also allow these ports.' : 'An empty list blocks all device ports.'}</span>
    </label>}
    {(mode === 'agents_only' || draft.phones) && <label className="grid min-w-0 gap-1">Lab phones
      <Input autoCapitalize="off" spellCheck={false} value={draft.phones} placeholder="tag:qa"
        onChange={event => change({ ...draft, phones: event.target.value })} />
      <span className="text-xs text-secondary">Separate enrolled aliases or tags with commas. Leave blank to allow none.</span>
    </label>}
    <details>
      <summary className="cursor-pointer font-medium">Device profiles ({draft.profiles.length})</summary>
      <p className="mt-2 text-xs text-secondary">Add a profile to describe a device that matches its session ID, model and system version.</p>
      {draft.profiles.map((row, index) => <fieldset key={index} className="my-3 grid min-w-0 gap-2 border-b border-separator pb-3">
        <legend className="mb-2">Profile {index + 1}</legend>
        <label className="grid min-w-0 gap-1">Session ID
          <Input autoComplete="off" autoCapitalize="off" spellCheck={false} value={row.session_id}
            onChange={event => update(index, { session_id: event.target.value.trim() })} />
        </label>
        <div className="grid min-w-0 gap-2 sm:grid-cols-2">
          <label className="grid min-w-0 gap-1">Model
            <Input value={row.model} onChange={event => update(index, { model: event.target.value })} />
          </label>
          <label className="grid min-w-0 gap-1">System version
            <Input value={row.os_version} onChange={event => update(index, { os_version: event.target.value })} />
          </label>
        </div>
        <label className="grid min-w-0 gap-1">Traits
          <Input autoCapitalize="off" spellCheck={false} value={row.traits} placeholder="form=phone,metro=yes"
            onChange={event => update(index, { traits: event.target.value })} />
        </label>
        {(mode === 'shared' || row.disposable_qa) && <label className="flex items-center gap-2 text-xs">
          <input type="checkbox" checked={!!row.disposable_qa}
            onChange={event => update(index, { disposable_qa: event.target.checked })} />
          Allow a clean start to erase this virtual device in shared mode
        </label>}
        <Button className="justify-self-start" variant="outline" aria-label={'Remove profile ' + (index + 1) + ' from draft'}
          onClick={() => change({ ...draft, profiles: draft.profiles.filter((_, i) => i !== index) })}>Remove from draft</Button>
      </fieldset>)}
      <Button className="mt-2" variant="outline" onClick={() => change({ ...draft, profiles: [
        ...draft.profiles, { session_id: '', model: '', os_version: '', traits: '' },
      ] })}>Add profile</Button>
    </details>
  </>;
}
