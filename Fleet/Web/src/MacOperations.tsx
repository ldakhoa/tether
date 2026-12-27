import { ChevronRight } from 'lucide-react';
import { useState, type ReactNode } from 'react';
import { Button } from './components/ui/button.tsx';
import { Input } from './components/ui/input.tsx';
import { SearchField } from './Filters.tsx';
import { ConfirmChange, HubPanel, useHubRead } from './HubPanel.tsx';
import { agentStatus, guideLink, issueReason, issueTitle, parseTags, pauseAgents, saveTags,
  type AgentHost, type Issue, type TaggedDevice } from './macOperations.ts';

export function MacOperations({ children }: {
  children: (control: (id: string) => ReactNode) => ReactNode;
}) {
  const [refresh, reload] = useState(0);
  const hosts = useHubRead<{ hosts: AgentHost[] }>('/api/v1/admin/hosts', refresh, 15000);
  const issues = useHubRead<{ total: number; items: Issue[] }>('/api/operations/attention', refresh, 15000);
  const [change, review] = useState<{ id: string; name: string; pause: boolean }>();
  const [notice, say] = useState('');
  const byId = new Map(hosts.result?.value?.hosts.map(host => [host.id, host]));
  const current = change && byId.get(change.id);
  function button(host: AgentHost) {
    const pause = !host.agent_draining;
    const text = pause ? 'Pause agents' : 'Resume agents';
    return <Button variant="outline" size="sm" hub aria-label={text + ' on ' + host.name} aria-haspopup="dialog"
      onClick={() => review({ id: host.id, name: host.name, pause })}>{text}…</Button>;
  }
  return <>
    <HubPanel read={issues} label="what needs attention">{({ items, total }) => total === 0
      ? <p className="px-(--card-inset) text-xs text-secondary">Nothing needs attention.</p>
      : <details className="fleet-card resource-panel" open>
        <summary className="resource-disclosure">
          <ChevronRight size={16} aria-hidden />Needs attention ({total})
        </summary>
        {total > items.length && <p className="py-2 text-xs text-secondary">Showing the first {items.length} of {total}.</p>}
        <ul className="resource-issues max-h-72 overflow-y-auto" tabIndex={0} aria-label="Needs attention">
          {items.map((issue, index) => {
            const guide = guideLink(issue.action);
            const host = issue.host_id && byId.get(issue.host_id);
            return <li key={JSON.stringify([issue.kind, issue.host_id, issue.device_id, index])}
              className="resource-row text-xs wrap-anywhere">
              <div className="min-w-0 flex-1 basis-44">
                <span className={issue.severity === 'problem' ? 'text-error' : 'text-warning'}>
                  {issue.severity === 'problem' ? 'Problem' : 'Warning'}
                </span> · {issueTitle(issue)}
                <p className="text-secondary">{[issue.label ?? issue.host_id, issue.device ?? issue.device_id,
                  issue.file, issue.pool, issue.slot != null && 'Slot ' + issue.slot, issue.baseline, issueReason(issue),
                  issue.since != null && 'Since ' + new Date(issue.since * 1000).toLocaleString()].filter(Boolean).join(' · ')}</p>
              </div>
              {guide && <a className="text-accent-text hover:underline" href={guide}
                target="_blank" rel="noreferrer">Read guide</a>}
              {issue.action.kind === 'resume' && host && host.agent_draining && button(host)}
            </li>;
          })}
        </ul>
      </details>}</HubPanel>
    <HubPanel read={hosts} label="agent access">{() => null}</HubPanel>
    {notice && <p role="status" className="px-(--card-inset) text-xs wrap-anywhere">{notice}</p>}
    {children(id => {
      const host = byId.get(id);
      return host && <div className="resource-row">
        <span className="min-w-28 flex-1 text-xs text-balance text-secondary">{agentStatus(host)}</span>
        {button(host)}
      </div>;
    })}
    {change && <ConfirmChange title={(change.pause ? 'Pause' : 'Resume') + ' agents on ' + change.name + '?'}
      action={change.pause ? 'Pause agents' : 'Resume agents'} destructive={false}
      disabled={!current || current.name !== change.name || current.agent_draining === change.pause}
      close={() => { review(undefined); reload(n => n + 1); }}
      confirm={async () => {
        const result = await pauseAgents(change.id, change.pause);
        say(change.name + (result.draining ? ' is paused for agents.' : ' accepts agent requests again.'));
      }}>
      <p>{change.pause ? 'Current work can finish. New agents will wait or use another eligible Mac. People can still open devices.'
        : 'Waiting agents can use this Mac as soon as it has room.'}</p>
      {(!current || current.name !== change.name || current.agent_draining === change.pause) &&
        <p role="alert">Agent access changed. Review the Mac again.</p>}
    </ConfirmChange>}
  </>;
}

function ChangeTags({ device, close, saved }: { device: TaggedDevice; close: () => void; saved: () => void }) {
  const [input, write] = useState(device.hub_tags.join(', '));
  const { tags, error } = parseTags(input);
  const unchanged = device.applies && tags?.join(',') === device.hub_tags.join(',');
  return <ConfirmChange title={'Tags for ' + (device.name ?? device.device)} action={tags?.length === 0 ? 'Clear hub tags' : 'Save tags'}
    close={close} disabled={!tags || unchanged} confirm={async () => { await saveTags(device, input); saved(); }}>
    <p className="text-xs text-secondary">{device.host_name} · {device.device}</p>
    <label className="grid gap-1">Hub tags, separated by commas
      <Input autoComplete="off" maxLength={560} spellCheck={false} value={input} aria-invalid={!!error}
        onChange={event => write(event.target.value)} placeholder="nightly, gpu" />
    </label>
    {error && <p className="text-error" role="alert">{error}</p>}
    <p>Leave the field empty to clear the hub tags. Tags from the Mac stay.</p>
    {!device.applies && <p>Another device has this ID now. Saving applies the tags to the current device.</p>}
    <p>Waiting bookings are checked against the new tags immediately and may end. Active holds continue.</p>
  </ConfirmChange>;
}

export function DeviceTags() {
  const devices = useHubRead<{ devices: TaggedDevice[] }>('/api/v1/admin/devices', 0);
  const [words, search] = useState('');
  const [chosen, choose] = useState<TaggedDevice>();
  const [notice, say] = useState('');
  return <section aria-label="Device tags" className="fleet-card mb-3 px-3">
    <div className="fleet-filters">
      <SearchField compact ariaLabel="Find device tags" placeholder="Find devices or tags…" value={words}
        shortcut={false} onChange={search} />
      <Button hub variant="outline" className="ml-auto" onClick={devices.reload}>Refresh tags</Button>
    </div>
    {notice && <p role="status" className="mb-2 text-xs wrap-anywhere">{notice}</p>}
    <HubPanel read={devices} label="device tags">{({ devices }) => {
      const visible = devices.filter(row => [row.host_name, row.device, row.name, row.platform, ...row.hub_tags,
        ...row.mac_tags ?? []].join(' ').toLowerCase().includes(words.trim().toLowerCase()));
      if (!visible.length) return <p className="fleet-empty">{devices.length ? 'No matching devices.' : 'No devices to tag.'}</p>;
      return <ul className="divide-y divide-separator">
        {visible.map(row => <li key={row.session} className="flex flex-wrap items-center gap-3 py-3 wrap-anywhere">
          <div className="min-w-0 flex-1 basis-40">
            <p className="font-medium">{row.name ?? row.device} · {row.host_name}</p>
            <p className="text-xs text-secondary">{[row.platform, row.kind, row.state].filter(Boolean).join(' · ')}</p>
          </div>
          <div className="min-w-0 flex-1 basis-40 text-xs">
            <p>Hub · {row.hub_tags.join(', ') || 'No tags'}</p>
            <p className="text-secondary">Mac · {row.mac_tags?.join(', ') || (row.mac_tags ? 'No tags' : 'Unknown')}</p>
            {!row.applies && <p className="text-warning">Hub tags belong to a previous device with this ID.</p>}
          </div>
          <Button hub variant="outline" aria-haspopup="dialog" aria-label={'Edit tags for ' + (row.name ?? row.device) + ' on ' + row.host_name}
            onClick={() => choose(row)}>Edit tags…</Button>
        </li>)}
      </ul>;
    }}</HubPanel>
    {chosen && <ChangeTags device={chosen} close={() => { choose(undefined); devices.reload(); }}
      saved={() => say('Updated tags for ' + (chosen.name ?? chosen.device) + ' on ' + chosen.host_name + '.')} />}
  </section>;
}
