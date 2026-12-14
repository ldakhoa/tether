import { Button } from './components/ui/button.tsx';
import { Choice, SearchField } from './Filters.tsx';
import { Switch } from './components/ui/switch.tsx';
import { Tooltip } from './components/ui/tooltip.tsx';
import { Clock3, Ellipsis, Laptop, Monitor, RefreshCw, Smartphone, Star, Tablet, Tv, Watch } from 'lucide-react';
import { useState, type ReactNode } from 'react';
import type { DeviceRow, FleetView, MacRow, SessionRow } from './dashboard.ts';

export function Device({ device, canOpen }: { device: DeviceRow; canOpen: boolean }) {
  const Symbol = device.platform === 'iPadOS' ? Tablet : device.platform === 'watchOS' ? Watch
    : device.platform === 'tvOS' ? Tv : Smartphone;
  const favoriteLabel = `Favorite ${device.name} on ${device.host}`;
  return (
    <div role="listitem" className="flex items-center gap-3 px-2.5 py-2.5 hover:bg-muted/60 sm:px-4">
      <div className="hidden shrink-0 text-muted-foreground sm:block">
        <Symbol size={18} strokeWidth={1.65} aria-hidden />
      </div>
      <div className="flex min-w-0 flex-1 flex-col gap-0.5 lg:flex-row lg:items-center lg:gap-4">
        <div className="min-w-0 flex-1 wrap-anywhere">
          <div className="font-medium">{device.name}</div>
          <div className="text-xs text-secondary">{device.detail}</div>
        </div>
        <div className="text-xs lg:w-[38%]">
          <div className="flex items-start gap-1.5" data-tone={device.status.tone}>
            <span className="fleet-dot" aria-hidden />
            <span className="min-w-0 wrap-anywhere">{device.status.text}</span>
          </div>
          {device.waiting && <div className="pl-3 text-secondary">{device.waiting}</div>}
        </div>
      </div>
      <div className="flex shrink-0 items-center gap-0.5 sm:gap-1">
        {device.toggleFavorite && <Tooltip label={device.favorite ? 'Remove from Favorites' : 'Add to Favorites'}>
          <Button variant="ghost" size="icon-sm" className="aria-pressed:text-warning" aria-label={favoriteLabel} aria-pressed={device.favorite}
            onClick={device.toggleFavorite}><Star size={16} fill={device.favorite ? 'currentColor' : 'none'} aria-hidden /></Button>
        </Tooltip>}
        {device.edit && <Tooltip label="Edit Name and Visibility">
          <Button variant="ghost" size="icon-sm" aria-label={`Edit name and visibility for ${device.name}`}
            onClick={device.edit}><Ellipsis size={17} aria-hidden /></Button>
        </Tooltip>}
        <Button variant="outline" size="sm" className="ml-1" onClick={device.open} disabled={!canOpen}
          aria-label={`Open ${device.name} on ${device.host}`}>Open</Button>
      </div>
    </div>
  );
}

function Waiting({ session, canOpen }: { session: SessionRow; canOpen: boolean }) {
  const [ending, setEnding] = useState(false);
  return (
    <div className="flex flex-wrap items-center gap-2 px-4 py-3">
      <Clock3 size={16} className="text-accent-text" aria-hidden />
      <div className="min-w-0 flex-1 wrap-anywhere">
        <div className="font-medium">{session.name}</div>
        <div className="text-xs text-secondary">{session.detail}</div>
      </div>
      {session.end && <Button variant="outline" size="sm" aria-label={`End your session on ${session.name}`}
        disabled={ending} onClick={async (event) => {
          setEnding(true);
          try { await session.end?.(event.currentTarget); } finally { setEnding(false); }
        }}>End</Button>}
      <Button size="sm" disabled={!canOpen || ending} onClick={session.resume}>Resume</Button>
    </div>
  );
}

export function WaitingSessions({ fleet }: { fleet: FleetView }) {
  if (!fleet.waiting.length) return null;
  return <div>
    <h2 className="fleet-heading">Waiting for you</h2>
    <div className="fleet-card divide-y divide-separator">
      {fleet.waiting.map(session => <Waiting key={session.key} session={session} canOpen={fleet.canOpen} />)}
    </div>
  </div>;
}

export function MacCard({ mac, children }: { mac: Omit<MacRow, 'open'>; children: ReactNode }) {
  const measurements = [['Load', mac.levelText], ['Processor', mac.cpu], ['Memory', mac.memory], ['Free devices', mac.free]];
  return (
    <div className="fleet-card px-4 py-3">
      <div className="flex items-center gap-3">
        <Monitor className="text-secondary" size={22} aria-hidden />
        <div className="min-w-0 flex-1 wrap-anywhere">
          <h3 className="text-sm font-semibold">{mac.name}</h3>
          <div className="flex items-start gap-1.5 text-xs text-secondary" data-tone={mac.connected ? 'free' : ''}>
            <span className="fleet-dot" aria-hidden />{mac.state}
          </div>
        </div>
        {children}
      </div>
      <dl className="mt-3 grid grid-cols-2 gap-x-3 gap-y-2 border-t border-separator pt-3 sm:grid-cols-4">
        {measurements.map(([label, value], index) => (
          <div key={label} className="min-w-0">
            <dt className="text-xs text-secondary">{label}</dt>
            <dd className="mt-0.5 truncate font-medium tabular-nums" title={value}>
              {index === 0 && <span className={`mark ${mac.level}`} aria-hidden />}{value}
            </dd>
          </div>
        ))}
      </dl>
      {mac.note && <p className={`mt-2 text-xs ${mac.over ? 'text-error' : 'text-secondary'}`}>{mac.note}</p>}
    </div>
  );
}

export function Overview({ fleet }: { fleet: FleetView }) {
  const { finding, hidden, find } = fleet;
  const connected = fleet.hosts.filter(host => host.connected).length;
  return (
    <div className="flex flex-col gap-5">
      <div className="flex items-center gap-3">
        <div className="flex-1">
          <h1 className="text-lg font-semibold tracking-tight">Devices</h1>
          <p className="text-xs text-secondary" role="status">{fleet.found}</p>
        </div>
        <Tooltip label="Refresh Devices">
          <Button variant="outline" size="icon" aria-label="Refresh Devices" onClick={fleet.refresh}>
            <RefreshCw size={15} strokeWidth={1.8} aria-hidden />
          </Button>
        </Tooltip>
      </div>
      <WaitingSessions fleet={fleet} />
      <div role="search" aria-label="Devices" className="flex flex-wrap items-center gap-2">
        <SearchField ariaLabel="Find devices" placeholder="Name, model, system or Mac" value={finding.words}
          className="basis-44" onChange={words => find({ ...finding, words }, hidden)} />
        <Choice ariaLabel="System" value={finding.version} options={[{ value: '', label: 'Any version' }, ...fleet.versions]}
          className="max-w-52" onValueChange={version => find({ ...finding, version }, hidden)} />
        {fleet.role === 'admin' && <div className="flex items-center gap-2 pl-1 text-xs">
          <span>Show hidden</span><Switch checked={hidden} aria-label="Show hidden devices" onCheckedChange={next => find(finding, next)} />
        </div>}
      </div>
      {fleet.groups.map(group => (
        <div key={group.key}>
          <h2 className="fleet-heading">{group.label} <span className="ml-1 rounded bg-muted px-1.5 py-0.5 text-[11px] font-normal tabular-nums">{group.entries.length}</span></h2>
          <div className="fleet-card divide-y divide-separator" role="list" aria-label={group.label}>
            {group.entries.map(device => <Device key={device.key} device={device} canOpen={fleet.canOpen} />)}
          </div>
        </div>
      ))}
      {!fleet.groups.length && <div className="fleet-card flex flex-col items-center gap-2 px-6 py-7 text-center">
        <Laptop size={30} strokeWidth={1.45} className="text-secondary" aria-hidden />
        {finding.words || finding.version ? <Button variant="outline" onClick={() => find({ words: '', version: '' }, hidden)}>Clear Filters</Button>
          : <p className="max-w-sm text-secondary">{connected ? 'Devices will appear here when a Mac reports them.' : 'Connect a Mac to make its devices available here.'}</p>}
      </div>}
      <div>
        <div className="mb-2 flex items-baseline justify-between">
          <h2 className="text-base font-semibold">Macs</h2>
          <span className="text-xs text-secondary">{connected} of {fleet.hosts.length} connected</span>
        </div>
        <div className="grid gap-3">
          {fleet.hosts.map(mac => <MacCard key={mac.id} mac={mac}>
            <Button variant="outline" size="sm" disabled={!fleet.canOpen || !mac.connected} onClick={mac.open}>Open Mac</Button>
          </MacCard>)}
          {!fleet.hosts.length && <p className="text-secondary">No Macs have been added to this fleet yet.</p>}
        </div>
      </div>
    </div>
  );
}
