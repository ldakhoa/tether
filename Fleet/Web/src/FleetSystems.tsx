import { useEffect, useState } from 'react';
import { Button } from './components/ui/button.tsx';
import { Input } from './components/ui/input.tsx';
import { Choice, SearchField } from './Filters.tsx';
import { ConfirmChange, HubPanel, useHubRead } from './HubPanel.tsx';
import { message, segment } from './hubRequest.ts';
import {
  baselinesRoute, componentRequest, componentsRoute, removeBaseline,
  type Baseline, type Operation, type Selection, type Systems,
} from './fleetSystems.ts';

const tags = ['google_apis', 'default', 'google_apis_playstore', 'aosp_atd', 'google_atd'];

function progress(row: { phase?: string; percent?: number }) {
  return [row.phase, row.percent != null && row.percent + '%'].filter(Boolean).join(' ');
}

function Result({ job }: { job: Operation }) {
  return <div className="grid min-w-0 gap-2 py-2 text-xs wrap-anywhere">
    <strong>{job.action} · {job.name ?? job.component ?? 'Systems'} · {job.origin} · {new Date(job.started_at * 1000).toLocaleString()}</strong>
    {job.hosts.map(row => <div key={row.id}>
      <p>{[row.name, row.result, progress(row), row.message].filter(Boolean).join(' · ')}</p>
      {row.components?.map((item, index) => <p key={index} className="ml-2 mt-1 text-secondary">
        {[item.platform, item.version, item.tag, item.abi, item.build, item.state,
          item.size_bytes > 0 && (item.size_bytes / 2 ** 30).toFixed(1) + ' GiB',
          item.devices && (item.devices.tether + item.devices.others) + ' devices'].filter(Boolean).join(' · ')}
      </p>)}
      {row.components?.length === 0 && <p>No installed systems.</p>}
      {!!row.unavailable?.length && <p>Tools unavailable · {row.unavailable.join(', ')}</p>}
    </div>)}
  </div>;
}

function RequestStatus({ request, review, done }: {
  request: { id: string; removal?: Selection };
  review: (selection: Selection, job: Operation) => void;
  done: () => void;
}) {
  const [finished, finish] = useState(false);
  const read = useHubRead<Operation>(componentsRoute + '/' + segment(request.id), 0, finished ? 0 : 2000);
  const settled = read.result?.value?.settled;
  useEffect(() => {
    if (!finished && settled) { finish(true); done(); }
  }, [settled, finished, done]);
  return <HubPanel read={read} label="system request">{job =>
    <div className="my-3 border-y border-separator py-2">
      <h3 role="status">{request.removal ? 'Removal preview' : 'System request'} · {job.settled ? 'Finished' : 'Working…'}</h3>
      <Result job={job} />
      {request.removal && job.settled && (job.hosts.length && job.hosts.every(host => host.result === 'would_remove')
        ? <Button variant="outline" aria-haspopup="dialog" onClick={() => review(request.removal!, job)}>Review removal…</Button>
        : <p>Choose only Macs that can remove the system, then preview again.</p>)}
    </div>
  }</HubPanel>;
}

const initial: Selection = { hosts: [], platform: 'ios', tag: tags[0], version: '', seconds: 1200 };

function SystemActions({ data, reload }: { data: Systems; reload: () => void }) {
  const [form, write] = useState(initial);
  const [busy, pending] = useState(false);
  const [error, fail] = useState('');
  const [request, track] = useState<{ id: string; removal?: Selection }>();
  const [plan, review] = useState<{ selection: Selection; removal?: Operation }>();
  const enabled = (selection: Selection) => data.settings.installs !== 'off' &&
    selection.hosts.length > 0 && selection.hosts.every(id => data.hosts.some(row =>
      row.id === id && row.connected && row.installs && row.installs !== 'off'));
  async function send(action: Operation['action'], selection: Selection, job?: Operation) {
    pending(true);
    fail('');
    try {
      const result = await componentRequest(selection, action, job);
      track({ id: result.id, removal: action === 'remove' && !job ? selection : undefined });
      reload();
    } catch (error) {
      fail(message(error));
      if (plan) throw error;
    } finally { pending(false); }
  }
  return <>
    <p className="my-2 text-xs text-secondary">Hub installations · {data.settings.installs} · iOS {data.settings.ios} · Android {data.settings.android}</p>
    {data.settings.installs === 'off' && <p>To install or remove systems, enable component-installs on the hub and the Mac.</p>}
    {!data.hosts.length ? <p className="fleet-empty">No Macs in this fleet.</p> : <fieldset className="grid min-w-0 gap-3" disabled={busy}>
      <legend className="mb-1 font-medium">Choose Macs</legend>
      {data.hosts.map(host => <div key={host.id} className="wrap-anywhere">
        <label className="flex items-center gap-2">
          <input type="checkbox" checked={form.hosts.includes(host.id)} disabled={!host.connected && !form.hosts.includes(host.id)}
            onChange={event => write({ ...form, hosts: event.target.checked
              ? [...form.hosts, host.id] : form.hosts.filter(id => id !== host.id) })} />
          {host.name} · {host.connected ? 'Installations ' + (host.installs ?? 'not reported') : 'Offline'}
        </label>
        {host.accepts_android_licences != null && <p className="ml-5 text-xs text-secondary">
          Android licenses · {host.accepts_android_licences ? 'Accepted automatically' : 'Manual acceptance'}</p>}
        {host.running.map(job => <p key={job.id} role="status">{job.component} · {progress(job)}</p>)}
      </div>)}
      <div className="flex flex-wrap items-center gap-2">
        <Choice ariaLabel="Platform" value={form.platform} options={[{ value: 'ios', label: 'iOS' }, { value: 'android', label: 'Android' }]}
          onValueChange={value => write({ ...form, platform: value === 'ios' ? 'ios' : 'android', version: '' })} />
        <Button hub variant="outline" disabled={!form.hosts.length} onClick={() => send('list', form)}>List installed</Button>
      </div>
      {enabled(form) && <>
        <label className="grid gap-1">{form.platform === 'ios' ? 'iOS version' : 'Android API level'}
          <Input value={form.version} placeholder={form.platform === 'ios' ? '26.0' : '35'} onChange={event => write({ ...form, version: event.target.value })} />
        </label>
        {form.platform === 'android' && <Choice ariaLabel="Image tag" value={form.tag} options={tags.map(value => ({ value, label: value }))}
          onValueChange={tag => write({ ...form, tag })} />}
        <label className="grid gap-1">Installation timeout (seconds)
          <Input type="number" value={form.seconds || ''} min="300" max="21600"
            onChange={event => write({ ...form, seconds: Number(event.target.value) })} />
        </label>
        <div className="flex flex-wrap gap-2">
          <Button hub aria-haspopup="dialog" disabled={!form.version.trim()} onClick={() => review({ selection: form })}>Install…</Button>
          <Button variant="outline" hub disabled={!form.version.trim()} onClick={() => send('remove', form)}>Preview removal</Button>
        </div>
      </>}
    </fieldset>}
    {error && <p role="alert" className="my-2 text-error">{error}</p>}
    {request && <RequestStatus key={request.id} request={request} done={reload}
      review={(selection, removal) => review({ selection, removal })} />}
    {plan && <ConfirmChange title={plan.removal ? 'Remove this system?' : 'Install this system?'}
      action={plan.removal ? 'Remove system' : 'Install system'} destructive={!!plan.removal}
      disabled={!enabled(plan.selection)} close={() => review(undefined)}
      confirm={() => send(plan.removal ? 'remove' : 'install', plan.selection, plan.removal)}>
      <p>{[plan.selection.platform, plan.selection.version, plan.selection.platform === 'android' && plan.selection.tag].filter(Boolean).join(' · ')}</p>
      <p>{plan.selection.hosts.map(id => data.hosts.find(host => host.id === id)?.name ?? id).join(', ')}</p>
      {plan.removal ? <>
        <Result job={plan.removal} />
        <p>Devices and saved versions that need this system can become unavailable.</p>
      </> : <p>This downloads system files on each selected Mac. It uses disk space and can delay bookings.</p>}
      {!enabled(plan.selection) && <p role="alert">The chosen Macs are no longer available for this change.</p>}
    </ConfirmChange>}
    <details className="my-3">
      <summary className="cursor-pointer font-medium">Recent system requests ({data.requests.length})</summary>
      {!data.requests.length && <p className="fleet-empty">No requests since the last hub restart.</p>}
      {data.requests.map(job => <div key={job.id} className="border-b border-separator py-2">
        <Result job={job} />
        <Button variant="outline" onClick={() => track({ id: job.id })}>Follow request</Button>
      </div>)}
    </details>
  </>;
}

type Removal = { row: Baseline; host: string; name: string };

function SavedDevices() {
  const read = useHubRead<{ items: Baseline[] }>(baselinesRoute, 0);
  const [search, filter] = useState('');
  const [plan, review] = useState<Removal>();
  const [busy, pending] = useState(false);
  const [notice, say] = useState('');
  const [error, fail] = useState('');
  async function preview(target: Removal) {
    pending(true);
    fail('');
    say('');
    try {
      const reply = await removeBaseline(target.row, target.host, false);
      if (reply.result === 'removable' && reply.host === target.host && reply.baseline === target.row.name + '@' + target.row.version) review(target);
      else say(target.name + ' · ' + reply.result.replaceAll('_', ' '));
    } catch (error) { fail(message(error)); }
    finally { pending(false); }
  }
  return <>
    <h2>Saved devices</h2>
    <div className="fleet-filters">
      <SearchField value={search} onChange={filter} shortcut={false} ariaLabel="Find saved devices" placeholder="Name, version or Mac…" />
      <Button variant="outline" hub onClick={read.reload}>Refresh versions</Button>
    </div>
    {notice && <p role="status">{notice}</p>}
    {error && <p role="alert" className="text-error">{error}</p>}
    <HubPanel read={read} label="saved devices">{({ items }) => {
      const shown = items.filter(row => [row.name + '@' + row.version, row.platform, row.kind, row.digest, ...row.hosts.map(host => host.host_name)]
        .join(' ').toLowerCase().includes(search.trim().toLowerCase()));
      if (!shown.length) return <p className="fleet-empty">{items.length ? 'No matching versions.' : 'No saved devices on connected Macs.'}</p>;
      return shown.map(row => <div key={JSON.stringify([row.name, row.version, row.digest])} className="grid gap-2 border-b border-separator py-3 wrap-anywhere">
        <strong>{row.name}@{row.version} · {row.platform} {row.kind} · {row.workers} workers</strong>
        {row.stale && <p className="text-warning">{row.stale.replaceAll('_', ' ')}</p>}
        <code className="text-xs text-secondary">{row.digest}</code>
        {row.hosts.map(host => <div className="flex flex-wrap items-center justify-between gap-2" key={host.host}>
          <span>{host.host_name}</span>
          {host.removes ? <Button variant="outline" hub disabled={busy} aria-haspopup="dialog"
            aria-label={'Review removing ' + row.name + '@' + row.version + ' from ' + host.host_name}
            onClick={() => preview({ row, host: host.host, name: host.host_name })}>Review removal…</Button>
            : <span className="text-xs text-secondary">Remove on the Mac only</span>}
        </div>)}
      </div>);
    }}</HubPanel>
    {plan && <ConfirmChange title={'Remove ' + plan.row.name + '@' + plan.row.version + ' from ' + plan.name + '?'}
      action="Remove saved version" close={() => { review(undefined); read.reload(); }}
      confirm={async () => {
        const reply = await removeBaseline(plan.row, plan.host, true);
        say(plan.name + ' · ' + reply.baseline + ' · ' + reply.result.replaceAll('_', ' '));
      }}>
      <p>This removes the saved version from the whole worker pool. Future bookings may no longer match.</p>
      <code>{plan.row.digest}</code>
    </ConfirmChange>}
  </>;
}

export function FleetSystems() {
  const read = useHubRead<Systems>(componentsRoute, 0, 15000);
  return <>
    <div className="my-3 flex flex-wrap items-center justify-between gap-2">
      <h2>Runtimes and images</h2>
      <Button variant="outline" hub onClick={read.reload}>Refresh systems</Button>
    </div>
    <HubPanel read={read} label="systems">{data => <SystemActions data={data} reload={read.reload} />}</HubPanel>
    <SavedDevices />
  </>;
}
