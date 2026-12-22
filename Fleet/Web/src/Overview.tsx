import { Button } from './components/ui/button.tsx';
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuTrigger } from './components/ui/dropdown-menu.tsx';
import { Choice, SearchField } from './Filters.tsx';
import { Switch } from './components/ui/switch.tsx';
import { Tooltip } from './components/ui/tooltip.tsx';
import { BookOpen, ChevronRight, Ellipsis, Glasses, Laptop, Monitor, RefreshCw, SlidersHorizontal, Smartphone, Star, Tablet, Tv, Watch } from 'lucide-react';
import { useId, useRef, useState, type ReactNode } from 'react';
import { hasDeviceFilters, toggleFavoritesOnly, type DeviceRow, type FleetView, type MacRow } from './dashboard.ts';
import { SessionList } from './Sessions.tsx';
import { EmptyDevices } from './EmptyDevices.tsx';
import { emptyDevicesState } from './emptyDevices.ts';
import { ViewMenu } from './DeviceViews.tsx';
import { useDeviceSelection } from './DeviceSelection.tsx';

const factorIcons = new Map([['phone', Smartphone], ['tablet', Tablet], ['foldable', BookOpen], ['watch', Watch], ['tv', Tv], ['headset', Glasses], ['other', Monitor]]);

export function Device({ device, canOpen, checkbox }: { device: DeviceRow; canOpen: boolean; checkbox?: ReactNode }) {
  const statusId = useId();
  const Symbol = factorIcons.get(device.factor ?? '') ?? (device.platform === 'iPadOS' ? Tablet : device.platform === 'watchOS' ? Watch
    : device.platform === 'tvOS' ? Tv : Smartphone);
  const favoriteLabel = `Favorite ${device.name} on ${device.host}`;
  return (
    <div role="listitem" className="relative flex scroll-mb-20 items-center gap-3 px-2.5 py-2.5 hover:bg-muted/60 has-checked:bg-selection sm:px-4">
      {checkbox ?? <div className="hidden shrink-0 text-muted-foreground sm:block">
        <Symbol size={18} strokeWidth={1.65} aria-hidden />
      </div>}
      <div className="flex min-w-0 flex-1 flex-col gap-0.5 lg:flex-row lg:items-center lg:gap-4">
        <div className="min-w-0 flex-1 wrap-anywhere">
          <div className="font-medium">{device.name}</div>
          <div className="text-xs text-secondary">{device.detail}</div>
        </div>
        <div className="text-xs lg:w-[38%]">
          <div className="flex items-start gap-1.5" data-tone={device.status.tone}>
            <span className="fleet-dot" aria-hidden />
            <span id={statusId} className="min-w-0 wrap-anywhere">{device.status.text}</span>
          </div>
          {device.waiting && <div className="pl-3 text-secondary">{device.waiting}</div>}
        </div>
      </div>
      {checkbox ? device.favorite && <Star size={16} aria-label="Favorite" fill="currentColor" className="text-warning" /> : <div className="flex shrink-0 items-center gap-0.5 sm:gap-1">
        {device.toggleFavorite && <Tooltip label={device.favorite ? 'Remove from Favorites' : 'Add to Favorites'}>
          <Button hub variant="ghost" size="icon-sm" data-list-key={`favorite:${device.key}`} className="aria-pressed:text-warning" aria-label={favoriteLabel} aria-pressed={device.favorite}
            onClick={device.toggleFavorite}><Star size={16} fill={device.favorite ? 'currentColor' : 'none'} aria-hidden /></Button>
        </Tooltip>}
        {device.edit && device.remove ? <DropdownMenu modal={false}>
          <DropdownMenuTrigger render={<Button hub variant="ghost" size="icon-sm" aria-label={`Actions for ${device.name} on ${device.host}`} />}>
            <Ellipsis size={17} aria-hidden />
          </DropdownMenuTrigger>
          <DropdownMenuContent>
            <DropdownMenuItem onClick={device.edit}>Edit details…</DropdownMenuItem>
            <DropdownMenuItem onClick={device.remove}><span className="text-error">Delete from Mac…</span></DropdownMenuItem>
          </DropdownMenuContent>
        </DropdownMenu> : device.edit && <Tooltip label="Edit Device Details">
          <Button hub variant="ghost" size="icon-sm" aria-label={`Edit details for ${device.name} on ${device.host}`}
            onClick={device.edit}><Ellipsis size={17} aria-hidden /></Button>
        </Tooltip>}
        <Button hub variant="outline" size="sm" data-list-item="main" data-list-key={`device:${device.key}`} className="ml-1" onClick={device.open} disabled={!canOpen || device.browserDisabled}
          aria-describedby={statusId} aria-label={`Open ${device.name} on ${device.host}`}>Open</Button>
      </div>}
    </div>
  );
}

export function WaitingSessions({ fleet }: { fleet: FleetView }) {
  if (!fleet.waiting.length) return null;
  return <div>
    <h2 className="fleet-heading">Waiting for you</h2>
    <SessionList rows={fleet.sessions.rows.filter(row => row.mine && row.waiting)} context="waiting" />
  </div>;
}

export function MacCard({ mac, children, noteId, availability }: {
  mac: Omit<MacRow, 'open'>; children: ReactNode; noteId?: string; availability?: string;
}) {
  const measurements = [['Load', mac.levelText], ['Processor', mac.cpu], ['Memory', mac.memory],
    availability ? ['For this build', availability] : [mac.browserDisabled ? 'Free for automation' : 'Free devices', mac.free]];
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
      {mac.note && <p id={noteId} className={`mt-2 text-xs ${mac.over ? 'text-error' : 'text-secondary'}`}>{mac.note}</p>}
      {mac.rescan && <div className="mt-3 flex flex-wrap items-center justify-between gap-2 border-t border-separator pt-2 text-xs text-secondary">
        <span role="status" className="min-w-28 flex-1">{mac.rescan.pending ? 'Requesting rescan…'
          : mac.rescan.wait ? `Rescan requested · retry in ${mac.rescan.wait}s` : 'Devices, runtimes and images'}</span>
        <Button hub variant="ghost" size="sm" aria-label={`Rescan devices and runtimes on ${mac.name}`}
          disabled={!mac.rescan.request} focusableWhenDisabled onClick={mac.rescan.request ?? undefined}>
          <RefreshCw className={mac.rescan.pending ? 'motion-safe:animate-spin' : ''} size={13} aria-hidden />Rescan
        </Button>
      </div>}
      {mac.inventory && <details className="group mt-3 border-t border-separator pt-2 text-xs">
        <summary className="flex cursor-pointer list-none items-center gap-1.5 py-1 font-medium text-secondary hover:text-foreground">
          <ChevronRight size={14} className="group-open:rotate-90" aria-hidden />
          {mac.inventory.label}
        </summary>
        <div className="space-y-1.5 pt-1 pl-5 wrap-anywhere">
          {mac.inventory.available.length ? <ul className="space-y-1.5">
            {mac.inventory.available.map(name => <li key={name}>{name}</li>)}
          </ul> : <p>No compatible runtimes or images.</p>}
          {mac.inventory.missing.map(message => <p className="text-secondary" key={message}>{message}</p>)}
        </div>
      </details>}
    </div>
  );
}

export function Overview({ fleet }: { fleet: FleetView }) {
  const selection = useDeviceSelection(fleet);
  const { finding, hidden, find } = fleet;
  const [expanded, setExpanded] = useState(false);
  const trigger = useRef<HTMLButtonElement>(null);
  const summary = [
    finding.version && (fleet.versions.find(option => option.value === finding.version)?.label || finding.version),
    finding.availability && fleet.availability?.find(option => option.value === finding.availability)?.label,
    finding.factor && fleet.factors?.find(option => option.value === finding.factor)?.label,
    finding.favorites && 'Favorites only',
    hidden && 'Including hidden',
  ].filter(Boolean).join(' · ');
  const filtered = hasDeviceFilters(finding);
  const clear = () => find({ words: '', version: '', group: finding.group }, hidden);
  const available = fleet.hosts.filter(host => host.create);
  return (
    <div className="flex flex-col gap-5">
      <div className="flex flex-wrap items-center gap-3">
        <div className="flex-1">
          <h1 className="text-lg font-semibold tracking-tight">Devices</h1>
          <p className="text-xs text-secondary" role="status">{fleet.total === 0 && !fleet.allHidden ? 'No devices' : fleet.found}</p>
        </div>
        {fleet.groupings && <div className="flex items-center gap-2 text-xs text-secondary">
          <span className="hidden sm:inline">Group by</span>
          <Choice ariaLabel="Group devices by" value={finding.group ?? ''} options={fleet.groupings}
            onValueChange={group => find({ ...finding, group }, hidden)} />
        </div>}
        {available.length === 1 && <Button hub size="sm" onClick={available[0].create!}>New device…</Button>}
        {available.length > 1 && <DropdownMenu modal={false}>
          <DropdownMenuTrigger render={<Button hub size="sm" />}>New device…</DropdownMenuTrigger>
          <DropdownMenuContent>
            {available.map(host => <DropdownMenuItem key={host.id} onClick={host.create!}>
              <Monitor size={14} aria-hidden /><span className="truncate">{host.name}</span>
            </DropdownMenuItem>)}
          </DropdownMenuContent>
        </DropdownMenu>}
        {selection.trigger}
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
        <Button ref={trigger} variant="outline" className="sm:hidden" aria-expanded={expanded} aria-controls="device-filters"
          onClick={() => setExpanded(!expanded)}>
          <SlidersHorizontal size={14} aria-hidden />Filters
        </Button>
        <div id="device-filters" className={expanded ? 'flex basis-full flex-wrap items-center gap-2 sm:contents' : 'hidden sm:contents'}
          onKeyDown={event => {
            if (event.key !== 'Escape' || event.defaultPrevented || !trigger.current?.getClientRects().length) return;
            event.preventDefault();
            setExpanded(false);
            trigger.current.focus();
          }}>
          <Choice ariaLabel="System" value={finding.version} options={[{ value: '', label: 'Any version' }, ...fleet.versions]}
            className="max-w-52 max-sm:flex-1 max-sm:basis-32" onValueChange={version => find({ ...finding, version }, hidden)} />
          {fleet.availability && <Choice ariaLabel="Device status" value={finding.availability ?? ''} options={fleet.availability}
            className="max-sm:flex-1 max-sm:basis-32" onValueChange={availability => find({ ...finding, availability }, hidden)} />}
          {fleet.factors && <Choice ariaLabel="Form factor" value={finding.factor ?? ''} options={fleet.factors}
            className="max-sm:flex-1 max-sm:basis-32" onValueChange={factor => find({ ...finding, factor: factor || undefined }, hidden)} />}
          {(fleet.accounts || finding.favorites) && <Tooltip label={finding.favorites ? 'Turn off Favorites only' : 'Show favorite devices only'}>
            <Button variant="outline" size="icon" aria-label="Favorites only" aria-pressed={!!finding.favorites}
              className="aria-pressed:bg-accent aria-pressed:text-warning" onClick={() => toggleFavoritesOnly(fleet)}>
              <Star size={15} fill={finding.favorites ? 'currentColor' : 'none'} aria-hidden />
            </Button>
          </Tooltip>}
          {fleet.role === 'admin' && <div className="flex items-center gap-2 pl-1 text-xs">
            <span>Show hidden</span><Switch checked={hidden} aria-label="Show hidden devices" onCheckedChange={next => find(finding, next)} />
          </div>}
        </div>
        {fleet.deviceViews && <ViewMenu key={fleet.memberId} fleet={fleet} views={fleet.deviceViews} />}
        {!expanded && summary && <p className="basis-full text-xs wrap-anywhere text-secondary sm:hidden">{summary}</p>}
      </div>
      {fleet.groups.map(group => (
        <details open key={group.key} className="group">
          <summary className="fleet-heading flex w-fit max-w-full items-center gap-1 rounded-sm hover:text-foreground">
            <ChevronRight className="shrink-0 group-open:rotate-90" size={14} aria-hidden />
            {selection.checkbox(group.entries, `Select group ${group.label}`)}
            <span className="wrap-anywhere">{group.label}</span>
            <span className="rounded bg-muted px-1.5 py-0.5 text-[11px] font-normal tabular-nums">{group.entries.length}</span>
          </summary>
          <div className="fleet-card divide-y divide-separator" role="list" aria-label={group.label}>
            {group.entries.map(device => <Device key={device.key} device={device} canOpen={fleet.canOpen}
              checkbox={selection.checkbox([device], `Select ${device.name} on ${device.host}`, true)} />)}
          </div>
        </details>
      ))}
      {selection.bar}
      {!fleet.groups.length && (fleet.allHidden || filtered || fleet.total > 0
        ? <div className="fleet-card flex flex-col items-center gap-2 px-6 py-7 text-center">
          <Laptop size={30} strokeWidth={1.45} className="text-secondary" aria-hidden />
          {fleet.allHidden ? <Button variant="outline" onClick={() => find(finding, true)}>Show hidden devices</Button>
            : <Button variant="outline" onClick={clear}>Clear Filters</Button>}
        </div>
        : <EmptyDevices state={emptyDevicesState(fleet.hosts, fleet.role === 'admin')} />)}
    </div>
  );
}

export function MacResources({ fleet }: { fleet: FleetView }) {
  const connected = fleet.hosts.filter(host => host.connected).length;
  return (
    <div className="mb-3 w-full">
      <div className="mb-3 flex flex-wrap items-baseline justify-between gap-2">
        <h2 className="text-lg font-semibold tracking-tight">Mac resources</h2>
        <span className="text-xs text-secondary">{connected} of {fleet.hosts.length} connected</span>
      </div>
      <div className="grid gap-3">
        {fleet.hosts.map(mac => <MacCard key={mac.id} mac={mac}>
          <Button hub variant="outline" size="sm" disabled={!fleet.canOpen || !mac.connected || mac.browserDisabled} onClick={mac.open}>Open Mac</Button>
        </MacCard>)}
        {!fleet.hosts.length && <p className="text-secondary">{fleet.role === 'admin' ? 'No Macs have been added to this fleet yet. Add one as shown under Devices.' : 'No Macs have been added to this fleet yet. Ask an administrator to add one.'}</p>}
      </div>
    </div>
  );
}
