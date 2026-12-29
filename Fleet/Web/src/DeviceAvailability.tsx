import { useState } from 'react';
import { Button } from './components/ui/button.tsx';
import { Input } from './components/ui/input.tsx';
import { NativeSelect } from './components/ui/native-select.tsx';
import { FilterTabs } from './Filters.tsx';
import { HubPanel, useHubRead } from './HubPanel.tsx';
import { usableTokens, type DeviceToken } from './newBooking.ts';
import { availabilityPath, availabilityViews, deviceEvidence, filters, requirements, slotSummary, systemAdvice,
  type Availability, type ModelList, type SavedList, type View } from './deviceAvailability.ts';

function Explanation({ path, refresh }: { path: string; refresh: number }) {
  const read = useHubRead<Availability>(path, refresh);
  return <HubPanel read={read} label="availability">{data => {
    const scoped = new URLSearchParams(path.split('?')[1]).has('tokenId');
    return <>
      <p role="status"><strong className="capitalize">{data.status}</strong> · {data.advice}</p>
      <p className="text-xs text-secondary">Account · {slotSummary(data.slots.account)}</p>
      {scoped && data.slots.token && <p className="text-xs text-secondary">Selected token · {slotSummary(data.slots.token)}</p>}
      {data.downloadable && <p>{systemAdvice(data.downloadable)}</p>}
      {data.creatable?.map((item, index) => <p key={index}>{item.model} · {item.platform} {item.osVersion}
        {item.image && ' · ' + item.image}{item.abi && ' · ' + item.abi}
        {item.deviceLocation && ' · ' + item.deviceLocation.toUpperCase() + ' (operator)'} · {item.open
        ? 'Can be created now' : 'Waiting for a free slot'}</p>)}
      {!data.items.length && <p>No existing devices match.</p>}
      <ul className="divide-y divide-separator">{data.items.map(row => <li className="py-2" key={row.sessionId}>
        <strong>{row.displayName || row.name}</strong> · {row.platform} {row.osVersion} · {row.host} · {row.status}
        {row.madeForBooking && ' · Made for your booking'}{row.saveBaseline && ' · Can be saved'}
        {row.blockers?.length ? row.blockers.map((issue, i) =>
          <p key={i}>{issue.message}{issue.retryable && ' Waiting may help.'}</p>)
          : row.reason && row.reason !== 'available' && <p>{row.reason.replaceAll('_', ' ')}</p>}
        {!!row.missing?.length && <p>Missing · {row.missing.join(', ')}</p>}
        {!!row.unknown?.length && <p>Unknown · {row.unknown.join(', ')}</p>}
        <details className="text-xs text-secondary"><summary className="cursor-pointer">Measurements and requirements</summary>
          {deviceEvidence(row).map((value, i) => <p key={i}>{value}</p>)}
        </details>
      </li>)}</ul>
      {!!data.available?.length && <details><summary className="cursor-pointer">Other models</summary>
        {data.available.map((row, i) => <p key={i}>{[row.model, row.platform, row.osVersion].filter(Boolean).join(' · ')}</p>)}
      </details>}
      {!!data.hosts.length && <details><summary className="cursor-pointer">Worker capacity</summary>
        {data.hosts.map((row, i) => <div key={i}>{[row.host, row.system, row.state, row.capacity].filter(Boolean).join(' · ')}
          {row.platforms?.filter(item => item.reason).map(item => <p key={item.platform}>{item.platform} · {item.reason?.replaceAll('_', ' ')}</p>)}</div>)}
      </details>}
    </>;
  }}</HubPanel>;
}

function Models({ path, refresh }: { path: string; refresh: number }) {
  const read = useHubRead<ModelList>(path, refresh);
  return <HubPanel read={read} label="models">{data => <>
    {data.cut && <p role="status">Showing the newest systems. Narrow the filters to see more.</p>}
    {!data.items.length && <p>No workers can make these models with their installed systems.</p>}
    <ul className="divide-y divide-separator">{data.items.map((row, index) => <li key={index} className="py-2">
      <strong>{row.name}</strong> · {row.platform} {row.osVersion} · {row.open} of {row.workers} workers free
      <p className="text-xs text-secondary">{[row.modelKey, row.kind, row.form, row.abi, row.image, row.imageTag,
        row.deviceLocation && row.deviceLocation.toUpperCase() + ' (operator)'].filter(Boolean).join(' · ')}</p>
    </li>)}</ul>
  </>}</HubPanel>;
}

function Versions({ refresh }: { refresh: number }) {
  const read = useHubRead<SavedList>('/api/account/baselines', refresh);
  return <HubPanel read={read} label="saved devices">{data => !data.items.length
    ? <p>No saved devices or recipes are available to you.</p>
    : <ul className="divide-y divide-separator">{data.items.map(row => <li key={[row.name, row.version, row.digest].join('/')} className="py-2">
      <strong>{row.name}@{row.version}</strong> · {row.platform} · {row.kind} · Workers {row.workers}
      {row.stale && <p className="text-warning">Unavailable · {row.stale.replaceAll('_', ' ')}</p>}
      <code className="block select-all text-xs text-secondary">{row.digest}</code>
    </li>)}</ul>}</HubPanel>;
}

function FindDevices({ view, refresh, tokens = [] }: { view: Exclude<View, 'saved'>; refresh: number; tokens?: DeviceToken[] }) {
  const [selected, choose] = useState('');
  const unavailable = !!selected && !tokens.some(t => t.id === selected);
  const [path, apply] = useState(() => availabilityPath(view, new FormData()));
  const [runs, run] = useState(0);
  const [edited, edit] = useState(false);
  return <>
    <form className="grid gap-3" onChange={() => edit(true)} onSubmit={event => {
      event.preventDefault();
      if (unavailable) return;
      apply(availabilityPath(view, new FormData(event.currentTarget), selected));
      run(n => n + 1);
      edit(false);
    }}>
      {view === 'devices' && (!!tokens.length || !!selected) && <label className="min-w-0">Check access for
        <NativeSelect value={selected} onChange={event => choose(event.target.value)}>
          <option value="">My account</option>
          {unavailable && <option disabled value={selected}>Token no longer available</option>}
          {tokens.map(t => <option key={t.id} value={t.id}>{t.name} · {t.id}</option>)}
        </NativeSelect>
      </label>}
      <div className="flex flex-wrap items-end gap-2">
        <label>Platform<NativeSelect name="platform">
          <option value="">All platforms</option><option value="ios">iOS and iPadOS</option><option value="android">Android</option>
        </NativeSelect></label>
        <label className="min-w-0 flex-1 basis-40">{filters.model}<Input name="model" autoComplete="off" /></label>
        <Button hub variant="outline" type="submit" disabled={unavailable}>{view === 'devices' ? 'Check availability' : 'Find models'}</Button>
      </div>
      <details><summary className="cursor-pointer text-secondary">More filters</summary>
        <div className="mt-2 grid grid-cols-[repeat(auto-fit,minmax(min(100%,12rem),1fr))] gap-2">
          <label>Device location<NativeSelect name="deviceLocation">
            <option value="">Any location</option><option value="eu">European Union</option><option value="us">United States</option>
          </NativeSelect></label>
          {Object.entries({ ...filters, ...(view === 'devices' ? requirements : {}) }).filter(([key]) => key !== 'model').map(([key, label]) =>
            <label key={key} className="min-w-0">{label}<Input name={key} autoComplete="off" maxLength={512} /></label>)}
        </div>
        <p className="text-xs text-secondary">The operator declares where a device is. Traffic routing and data storage are separate.</p>
      </details>
    </form>
    {unavailable ? <p role="alert">This token is no longer available. Choose another token or your account.</p>
      : edited ? <p role="status">Apply your filters to update the results.</p>
      : view === 'devices' ? <Explanation path={path} refresh={refresh + runs} /> : <Models path={path} refresh={refresh + runs} />}
  </>;
}

function AccountDevices({ refresh }: { refresh: number }) {
  const account = useHubRead<{ tokens?: DeviceToken[] }>('/api/account', refresh);
  return <HubPanel read={account} label="device tokens">{data =>
    <FindDevices view="devices" refresh={refresh} tokens={usableTokens(data.tokens ?? [], Date.now() / 1000)} />}
  </HubPanel>;
}

export function DeviceAvailability({ refresh }: { refresh: number }) {
  const [open, toggle] = useState(false);
  const [view, select] = useState<View>('devices');
  return <details className="my-2 border-y border-border p-2 wrap-anywhere" onToggle={event => toggle(event.currentTarget.open)}>
    <summary className="cursor-pointer font-medium">Find a device</summary>
    {open && <div className="mt-2 grid min-w-0 gap-3">
      <p className="text-xs text-secondary">Check what your account can book. This does not hold or start a device.</p>
      <FilterTabs ariaLabel="Find a device" value={view} options={[...availabilityViews]} onValueChange={value => select(value as View)} />
      {view === 'saved' ? <Versions refresh={refresh} />
        : view === 'devices' ? <AccountDevices refresh={refresh} /> : <FindDevices view={view} refresh={refresh} />}
    </div>}
  </details>;
}
