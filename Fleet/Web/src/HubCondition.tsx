import { useState } from 'react';
import { Button } from './components/ui/button.tsx';
import { Input } from './components/ui/input.tsx';
import { NativeSelect } from './components/ui/native-select.tsx';
import { CopyCommand } from './EmptyDevices.tsx';
import { HubPanel, useHubRead } from './HubPanel.tsx';
import { HubLogExport } from './HubLogExport.tsx';
import { AdmissionSample } from './AdmissionSample.tsx';
import { MailRelay } from './MailRelay.tsx';
import { HubAccessPlan } from './HubAccessPlan.tsx';
import { alertSummary, certificateWarnings, deliveryStatus, levels, logCommand, periods, storageRows, uptime, type Access, type Condition, type Delivery } from './hubCondition.ts';

const time = (seconds?: number) => seconds == null ? 'Unknown' : new Date(seconds * 1000).toLocaleString();

function TerminalChecks() {
  const [open, setOpen] = useState(false);
  const [level, setLevel] = useState('warn');
  const [period, setPeriod] = useState('1h');
  const [lines, setLines] = useState('100');
  const command = logCommand(level, period, lines);
  return <details className="border-t border-separator pt-3" onToggle={event => setOpen(event.currentTarget.open)}>
    <summary className="cursor-pointer font-medium">Hub logs and local checks</summary>
    <div className="mt-3 grid min-w-0 gap-3">
      <p>Run this command in a terminal configured for this hub with an administrator token.
        Save the output as a JSON file. Lines with private details stay on the hub computer.</p>
      <div className="flex flex-wrap items-end gap-2">
        <label>Level and above<NativeSelect value={level} onChange={event => setLevel(event.target.value)}>
          {levels.map(value => <option key={value}>{value}</option>)}
        </NativeSelect></label>
        <label>Past<NativeSelect value={period} onChange={event => setPeriod(event.target.value)}>
          {periods.map(value => <option key={value}>{value}</option>)}
        </NativeSelect></label>
        <label>Lines<Input className="w-24" type="number" min={1} max={1000} value={lines}
          onChange={event => setLines(event.target.value)} /></label>
      </div>
      {command ? <CopyCommand key={command} command={command + ' --json'} /> : <p role="alert">Enter 1 to 1000 whole lines.</p>}
      {open && <HubLogExport />}
      {open && <AdmissionSample />}
      <h3 className="font-medium">Workers on the host</h3>
      <p>Check the local supervisor on the computer running the workers. For a pool, use the path to its workers file.</p>
      <CopyCommand command="tether-fleet service status" />
      <CopyCommand command="tether-fleet doctor workers workers.json" />
    </div>
  </details>;
}

export function HubCondition() {
  const [refresh, update] = useState(0);
  const status = useHubRead<Condition>('/api/v1/admin/status', refresh, 30000);
  const delivery = useHubRead<Delivery>('/api/account/delivery', refresh);
  const access = useHubRead<Access>('/api/v1/admin/access', refresh, 30000);
  return <div className="grid min-w-0 gap-3 wrap-anywhere">
    <div className="flex flex-wrap items-center justify-between gap-2">
      <h2>Hub status</h2>
      <Button hub variant="outline" onClick={() => update(n => n + 1)}>Refresh status</Button>
    </div>
    <HubPanel read={status} label="hub status">{({ hub, hosts, booking_states, alerts, storage, eventHistory }) => <>
      <div>
        <p>Tether {hub.version} · {hub.running ? 'Running' : 'Stopped'}</p>
        <p className="detail">Started {time(hub.started_at)}</p>
        {hub.settings_reload && <p className={hub.settings_reload.result === 'refused' ? 'text-error' : 'detail'}>
          Settings {hub.settings_reload.result} · {time(hub.settings_reload.at)}
        </p>}
      </div>
      {eventHistory?.failing && <p role="alert" className="text-error">The hub cannot save event history.</p>}
      <dl className="grid grid-cols-[auto_1fr] gap-x-3 gap-y-2 text-right tabular-nums">
        {hub.running && <>
          <dt className="text-left text-secondary">Uptime</dt>
          <dd>{uptime(hub.started_at, Date.now() / 1000)}</dd>
        </>}
        <dt className="text-left text-secondary">Fleet</dt>
        <dd>{hosts.length ? hosts.filter(row => row.connected).length + ' of ' + hosts.length +
          (hosts.length === 1 ? ' Mac connected' : ' Macs connected') : 'No Macs registered'}</dd>
        <dt className="text-left text-secondary">Bookings</dt>
        <dd>{booking_states.held} held · {booking_states.waiting} waiting · {booking_states.ending} ending</dd>
        <dt className="text-left text-secondary">Alerts</dt>
        <dd>{alertSummary(alerts)}</dd>
      </dl>
      <h3 className="border-t border-separator pt-3 font-medium">Storage</h3>
      <dl className="grid grid-cols-[1fr_auto] gap-x-3 gap-y-2">
        {storageRows(storage).map(row => <div key={row.label} className="contents">
          <dt className="text-secondary">{row.label}</dt><dd className="text-right tabular-nums">{row.amount}</dd>
        </div>)}
      </dl>
    </>}</HubPanel>
    <h3 className="border-t border-separator pt-3 font-medium">Mail and review webhooks</h3>
    <HubPanel read={delivery} label="delivery settings">{info => <>
      <p>{deliveryStatus(info).mail} · <a className="underline" href="#hooks">{deliveryStatus(info).hooks}</a></p>
      <p className="detail">Configure mail on the hub computer. This check sends no messages.</p>
      <MailRelay />
    </>}</HubPanel>
    <h3 className="border-t border-separator pt-3 font-medium">Address and certificate</h3>
    <HubPanel read={access} label="address and certificate">{info => {
      const { certificate, served, tunnel } = info;
      return <>
        <div>
          <p>{info.origin || 'No public address configured'}</p>
          <p className="detail">{info.https ? 'The hub serves HTTPS directly.' : 'The hub uses HTTP. A proxy may provide HTTPS.'}</p>
        </div>
        {certificateWarnings(info).map(problem => <p key={problem} role="alert" className="text-warning">{problem}</p>)}
        {!certificate ? <p>No certificate managed by this hub.</p> : certificate.names && <div>
          <p>{certificate.names.join(', ')}</p>
          <p className="detail">Issued {time(certificate.issued)} · Expires {time(certificate.expires)}</p>
          <p className="detail">Renewal · {certificate.renewal?.replaceAll('_', ' ') ?? 'Unknown'}</p>
        </div>}
        {served && (!certificate?.names || !served.expires || served.expires !== certificate.expires) &&
          <p>Active certificate expires {time(served.expires)}</p>}
        <p>{tunnel ? 'Tunnel · ' + tunnel.state + ' since ' + time(tunnel.since) : 'Tunnel off'}</p>
        <HubAccessPlan />
      </>;
    }}</HubPanel>
    {status.result?.value && <TerminalChecks />}
  </div>;
}
