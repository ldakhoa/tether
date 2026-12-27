import type { Preview } from './devicePreview.ts';
import { DevicePreview } from './DevicePreview.tsx';
import { BookingUsage } from './BookingUsage.tsx';
import { EventHistory } from './EventHistory.tsx';
import { DeviceTags, MacOperations } from './MacOperations.tsx';
import { DeviceGlyphShape, type DeviceShape } from '../../../Packages/TetherWebShared/DeviceGlyph.tsx';
import { Button } from './components/ui/button.tsx';
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuTrigger } from './components/ui/dropdown-menu.tsx';
import { Choice, FilterPopover, FilterTabs, SearchField } from './Filters.tsx';
import { Switch } from './components/ui/switch.tsx';
import { Tooltip } from './components/ui/tooltip.tsx';
import { ChevronRight, Ellipsis, Eye, Laptop, ListFilter, Monitor, RefreshCw, SlidersHorizontal, Star, Tags } from 'lucide-react';
import { useCallback, useId, useState, type ReactNode } from 'react';
import { byComputer, hasDeviceFilters, sharedReading, toggleFavoritesOnly, type DeviceRow, type FleetView, type MacRow } from './dashboard.ts';
import { SessionList } from './Sessions.tsx';
import { EmptyDevices } from './EmptyDevices.tsx';
import { emptyDevicesState } from './emptyDevices.ts';
import { ViewMenu } from './DeviceViews.tsx';
import { useDeviceSelection } from './DeviceSelection.tsx';
import { HubPanel, useHubRead } from './HubPanel.tsx';
import { fleetCounts, type MemberOverview } from './memberOverview.ts';

function deviceShape({ factor, platform, model, name }: DeviceRow): DeviceShape {
  const label = model || name;
  if (factor === 'foldable') return /\b(flip|razr)\b/i.test(label) ? 'flip' : 'foldable';
  if (factor === 'tablet' || platform === 'iPadOS') return 'tablet';
  if (factor === 'watch' || platform === 'watchOS') return 'watch';
  if (factor === 'tv' || platform === 'tvOS') return 'tv';
  if (factor === 'headset' || platform === 'visionOS') return 'headset';
  if (platform === 'android') return 'android';
  return /\biPhone (?:SE|[4-8]s?)\b/i.test(label) ? 'home' : 'phone';
}

export function Device({ device, canOpen, checkbox, preview }: {
  device: DeviceRow; canOpen: boolean; checkbox?: ReactNode; preview?: (source: Preview) => void;
}) {
  const source = device.preview;
  const label = device.name + ' on ' + device.host;
  const statusId = useId();
  const favoriteLabel = `Favorite ${device.name} on ${device.host}`;
  return (
    <div role="listitem" className="device-row relative flex scroll-mb-20 items-center gap-3 px-(--card-inset) hover:bg-muted/60 has-checked:bg-selection">
      {checkbox ?? <div className="fleet-device-tile hidden shrink-0 sm:block" data-state={device.state}>
        <DeviceGlyphShape kind={deviceShape(device)} />
      </div>}
      <div className="flex min-w-0 flex-1 flex-col gap-0.5 py-2 lg:flex-row lg:items-center lg:gap-4">
        <div className="device-identity min-w-0 flex-1 wrap-anywhere">
          <div className="font-medium">{device.name}</div>
          <div className="text-xs text-secondary">{device.detail}</div>
        </div>
        <div className="text-xs text-balance lg:w-[30%]">
          <div className="flex items-start gap-1.5" data-tone={device.status.tone}>
            <span className="fleet-dot" aria-hidden />
            <span id={statusId} className="min-w-0 wrap-anywhere">{device.status.text}</span>
          </div>
          {device.waiting && <div className="pl-3 text-secondary">{device.waiting}</div>}
        </div>
      </div>
      {checkbox ? device.favorite && <Star size={16} aria-label="Favorite" fill="currentColor" className="text-warning" /> : <div className="device-actions flex shrink-0 items-center gap-0.5 sm:gap-1">
        {source && preview && <Button hub variant="ghost" size="icon-sm" aria-haspopup="dialog"
          aria-label={'Preview ' + label} onClick={event => preview({ ...source, label, trigger: event.currentTarget })}>
          <Eye size={15} aria-hidden />
        </Button>}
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
        <Button hub variant="outline" size="sm" data-list-item="main" data-list-key={`device:${device.key}`} className="device-open ml-1" onClick={device.open} disabled={!canOpen || device.browserDisabled}
          aria-describedby={statusId} aria-label={`Open ${device.name} on ${device.host}`}>
          <span>Open</span><ChevronRight size={16} strokeWidth={2.25} className="hidden" aria-hidden />
        </Button>
      </div>}
    </div>
  );
}

export function WaitingSessions({ fleet }: { fleet: FleetView }) {
  if (!fleet.waiting.length) return null;
  return <div className="fleet-waiting">
    <h2 className="fleet-heading">Waiting for you</h2>
    <SessionList rows={fleet.sessions.rows.filter(row => row.mine && row.waiting)} context="waiting" />
  </div>;
}

function MacHeading({ name, state, connected, children }: {
  name: string; state: string; connected: boolean; children?: ReactNode;
}) {
  return <div className="flex items-center gap-2">
    <Monitor className="shrink-0 text-secondary" size={16} aria-hidden />
    <div className="min-w-0 flex-1 py-3 wrap-anywhere">
      <h3 className="text-sm font-semibold">{name}</h3>
      <MacState state={state} connected={connected} />
    </div>
    {children}
  </div>;
}

function MacState({ state, connected }: { state: string; connected: boolean }) {
  return <div className="flex items-start gap-1.5 text-xs text-balance text-secondary" data-tone={connected ? 'free' : ''}>
    <span className="fleet-dot" aria-hidden />{state}
  </div>;
}

/** A Mac's readings, the first of them its load. */
function MacReadings({ mac, more, noteId }: { mac: Omit<MacRow, 'open'>; more: string[][]; noteId?: string }) {
  const measurements = [['Load', mac.levelText], ['Processor', mac.cpu], ['Memory', mac.memory], ...more];
  return <div className="border-t border-separator py-3">
    <dl className="grid grid-cols-2 gap-x-3 gap-y-2 sm:grid-cols-4">
      {measurements.map(([label, value], index) => (
        <div key={label} className="min-w-0">
          <dt className="text-xs text-secondary">{label}</dt>
          <dd className="font-medium wrap-anywhere tabular-nums" title={value}>
            {index === 0 && <span className={`mark ${mac.level}`} aria-hidden />}{value}
          </dd>
        </div>
      ))}
    </dl>
    {mac.note && <p id={noteId} className={`mt-2 text-xs ${mac.over ? 'text-error' : 'text-secondary'}`}>{mac.note}</p>}
  </div>;
}

function MacRescan({ mac }: { mac: Omit<MacRow, 'open'> }) {
  return mac.rescan && <div className="resource-row text-xs text-secondary">
    <span role="status" className="min-w-28 flex-1">{mac.rescan.pending ? 'Requesting rescan…'
      : mac.rescan.wait ? `Rescan requested · retry in ${mac.rescan.wait}s` : 'Devices, runtimes and images'}</span>
    <Button hub variant="ghost" size="sm" aria-label={`Rescan devices and runtimes on ${mac.name}`}
      disabled={!mac.rescan.request} focusableWhenDisabled onClick={mac.rescan.request ?? undefined}>
      <RefreshCw className={mac.rescan.pending ? 'motion-safe:animate-spin' : ''} size={13} aria-hidden />Rescan
    </Button>
  </div>;
}

function MacInventory({ inventory }: { inventory: MacRow['inventory'] }) {
  return inventory && <details className="border-t border-separator text-xs">
    <summary className="resource-disclosure text-secondary">
      <ChevronRight size={16} aria-hidden />
      {inventory.label}
    </summary>
    <div className="space-y-1 pb-3 pl-6 wrap-anywhere">
      {inventory.available.length ? <ul className="m-0">
        {inventory.available.map(name => <li key={name}>{name}</li>)}
      </ul> : <p>No compatible runtimes or images.</p>}
      {inventory.missing.map(message => <p className="text-secondary" key={message}>{message}</p>)}
    </div>
  </details>;
}

const freeLabel = (mac: Omit<MacRow, 'open'>) => mac.browserDisabled ? 'Free for automation' : 'Free devices';

export function MacCard({ mac, children, noteId, availability, management }: {
  mac: Omit<MacRow, 'open'>; children: ReactNode; noteId?: string; availability?: string; management?: ReactNode;
}) {
  return (
    <div className="fleet-card resource-panel">
      <MacHeading name={mac.name} state={mac.state} connected={mac.connected}>{children}</MacHeading>
      <MacReadings mac={mac} noteId={noteId} more={[availability ? ['For this build', availability] : [freeLabel(mac), mac.free]]} />
      <MacRescan mac={mac} />
      {management}
      <MacInventory inventory={mac.inventory} />
    </div>
  );
}

/** One computer that is connected several times: its load once, then what each connection offers. */
export function ComputerCard({ macs, open, management }: {
  macs: MacRow[]; open: (mac: MacRow) => ReactNode; management?: (id: string) => ReactNode;
}) {
  const { reading, inventory } = sharedReading(macs);
  const connected = macs.filter(mac => mac.connected);
  const lead = connected.find(mac => !mac.browserDisabled) ?? macs[0];
  return (
    <div className="fleet-card resource-panel">
      <MacHeading name={lead.name} state={`One Mac · ${connected.length} of ${macs.length} connections active`}
        connected={connected.length > 0} />
      <MacReadings mac={reading} more={[]} />
      <div className="grid gap-3 pb-3">
        {macs.map(mac => <div key={mac.id} role="group" aria-label={mac.name} className="rounded-lg border border-separator px-3">
          <div className="flex flex-wrap items-center gap-3 py-3">
            <div className="min-w-0 flex-1 basis-44 wrap-anywhere">
              <h4 className="text-sm font-medium">{mac.name}</h4>
              <MacState state={mac.state} connected={mac.connected} />
              <p className="text-xs text-secondary tabular-nums">{freeLabel(mac)}: {mac.free}</p>
            </div>
            {open(mac)}
          </div>
          <MacRescan mac={mac} />
          {management?.(mac.id)}
          {!inventory && <MacInventory inventory={mac.inventory} />}
        </div>)}
      </div>
      <MacInventory inventory={inventory} />
    </div>
  );
}

export function Overview({ fleet }: { fleet: FleetView }) {
  const selection = useDeviceSelection(fleet);
  const [preview, showPreview] = useState<Preview>();
  const closePreview = useCallback(() => showPreview(undefined), []);
  const [tags, toggleTags] = useState(false);
  const admin = fleet.accounts && fleet.role === 'admin';
  const { finding, hidden, find } = fleet;

  const summary = [
    finding.version && (fleet.versions.find(option => option.value === finding.version)?.label || finding.version),
    finding.factor && fleet.factors?.find(option => option.value === finding.factor)?.label,
    finding.favorites && 'Favorites only',
    hidden && 'Including hidden',
  ].filter(Boolean).join(' · ');
  const filtered = hasDeviceFilters(finding);
  const clear = () => find({ words: '', version: '', group: finding.group }, hidden);
  const available = fleet.hosts.filter(host => host.create);
  return (
    <div className="fleet-devices">
      <div className="fleet-page-header">
        <div className="flex min-w-14 flex-1 flex-wrap items-center gap-x-3" data-empty={fleet.allHidden || (filtered && !fleet.groups.length)}>
          <h1 tabIndex={-1}>Devices</h1>
          <p className="text-xs text-secondary" role="status">{fleet.total === 0 && !fleet.allHidden ? 'No devices' : fleet.found}</p>
        </div>
        {available.length === 1 && <Button hub size="sm" onClick={available[0].create!}>New device…</Button>}
        {available.length > 1 && <DropdownMenu modal={false}>
          <DropdownMenuTrigger render={<Button hub size="sm" />}>New device…</DropdownMenuTrigger>
          <DropdownMenuContent>
            {available.map(host => <DropdownMenuItem key={host.id} onClick={host.create!}>
              <Monitor size={14} aria-hidden /><span className="truncate">{host.name}</span>
            </DropdownMenuItem>)}
          </DropdownMenuContent>
        </DropdownMenu>}
        {admin && <Button variant="outline" className="device-tool" aria-label="Device tags" aria-expanded={tags} onClick={() => toggleTags(!tags)}>
          <Tags className="hidden" size={15} aria-hidden /><span>Device tags</span>
        </Button>}
        {selection.trigger}
        <Tooltip label="Refresh Devices">
          <Button variant="outline" size="icon" className="fleet-refresh" aria-label="Refresh Devices" onClick={fleet.refresh}>
            <RefreshCw size={15} strokeWidth={1.8} aria-hidden />
          </Button>
        </Tooltip>
      </div>
      {admin && tags && <DeviceTags />}
      <WaitingSessions fleet={fleet} />
      <div role="search" aria-label="Devices" className="fleet-filters">
        {fleet.availability && <FilterTabs ariaLabel="Device status" value={finding.availability ?? ''} options={fleet.availability.map(option => ({
          ...option, label: option.value === '' ? 'All' : option.value === 'held' ? 'In use' : option.label,
        }))}
          onValueChange={availability => find({ ...finding, availability }, hidden)} />}
        <SearchField compact ariaLabel="Find devices" placeholder="Find devices…" value={finding.words}
          className="ml-auto" onChange={words => find({ ...finding, words }, hidden)} />
        <div className="fleet-filter-actions flex min-w-0 flex-wrap items-center gap-1">
          <FilterPopover name="Add filter" icon={<ListFilter size={15} aria-hidden />} active={!!(finding.factor || finding.version || hidden)}>
            <label className="flex items-center justify-between gap-3">System
              <Choice ariaLabel="System" value={finding.version} options={[{ value: '', label: 'Any version' }, ...fleet.versions]}
                className="max-w-44" onValueChange={version => find({ ...finding, version }, hidden)} />
            </label>
            {fleet.factors && <label className="flex items-center justify-between gap-3">Form factor
              <Choice ariaLabel="Form factor" value={finding.factor ?? ''} options={fleet.factors}
                className="max-w-40" onValueChange={factor => find({ ...finding, factor: factor || undefined }, hidden)} />
            </label>}
            {fleet.role === 'admin' && <div className="flex items-center justify-between gap-2">
              Show hidden devices<Switch checked={hidden} aria-label="Show hidden devices" onCheckedChange={next => find(finding, next)} />
            </div>}
          </FilterPopover>
          {fleet.groupings && <FilterPopover name="Display options" icon={<SlidersHorizontal size={15} aria-hidden />}>
            <label className="flex items-center justify-between gap-2">Group by
              <Choice ariaLabel="Group devices by" value={finding.group ?? ''} options={fleet.groupings}
                onValueChange={group => find({ ...finding, group }, hidden)} />
            </label>
          </FilterPopover>}
          {(fleet.accounts || finding.favorites) && <Tooltip label={finding.favorites ? 'Turn off Favorites only' : 'Show favorite devices only'}>
            <Button variant="outline" size="icon" aria-label="Favorites only" aria-pressed={!!finding.favorites}
              className="aria-pressed:bg-accent aria-pressed:text-warning" onClick={() => toggleFavoritesOnly(fleet)}>
              <Star size={14} fill={finding.favorites ? 'currentColor' : 'none'} aria-hidden />
            </Button>
          </Tooltip>}
          {fleet.deviceViews && <ViewMenu key={fleet.memberId} fleet={fleet} views={fleet.deviceViews} />}
        </div>
      </div>
      {summary && <div className="flex flex-wrap items-center gap-2 px-3 pb-2 text-xs text-secondary">
        <span className="wrap-anywhere">{summary}</span>
        <Button size="sm" variant="ghost" onClick={() => find({ words: finding.words, group: finding.group, version: '', availability: finding.availability }, false)}>Clear filters</Button>
      </div>}
      {fleet.groups.map(group => (
        <details open key={group.key} className="fleet-group group">
          <summary className="fleet-heading">
            <ChevronRight className="shrink-0 group-open:rotate-90" size={14} aria-hidden />
            {selection.checkbox(group.entries, `Select group ${group.label}`)}
            <span className="wrap-anywhere">{group.label}</span>
            <span className="rounded bg-muted px-2 py-0.5 text-xs font-normal tabular-nums">{group.entries.length}</span>
          </summary>
          <div className="fleet-rows fleet-card" role="list" aria-label={group.label}>
            {group.entries.map(device => <Device key={device.key} device={device} canOpen={fleet.canOpen} preview={showPreview}
              checkbox={selection.checkbox([device], `Select ${device.name} on ${device.host}`, true)} />)}
          </div>
        </details>
      ))}
      {preview && <DevicePreview selection={preview} groups={fleet.groups} close={closePreview} />}
      {selection.bar}
      {!fleet.groups.length && (fleet.allHidden || filtered || fleet.total > 0
        ? <div className="fleet-empty">
          <Laptop size={30} strokeWidth={1.45} className="text-secondary" aria-hidden />
          <p className="text-secondary">{fleet.allHidden ? 'All devices are hidden' : 'No matching devices'}</p>
          {fleet.allHidden ? <Button variant="outline" onClick={() => find(finding, true)}>Show hidden devices</Button>
            : <Button onClick={clear}>Clear Filters</Button>}
        </div>
        : <EmptyDevices state={emptyDevicesState(fleet.hosts, fleet.role === 'admin')} />)}
    </div>
  );
}

function FleetAvailability() {
  const read = useHubRead<MemberOverview>('/api/account/overview', 0, 10000);
  return <HubPanel read={read} label="fleet availability">{value => {
    const { summary, states, work, readings } = fleetCounts(value);
    return <details className="fleet-card resource-panel">
      <summary className="resource-disclosure">
        <ChevronRight size={16} aria-hidden />
        <span className="flex flex-1 flex-wrap items-baseline justify-between gap-x-2">
          {summary} <span className="text-xs font-normal text-secondary">{work}</span>
        </span>
      </summary>
      {!!value.devices.total && <dl className="grid grid-cols-2 gap-x-4 gap-y-2 border-t border-separator py-3 text-xs sm:grid-cols-4">
        {states.map(({ label, count }) => <div key={label} className="flex justify-between gap-2">
          <dt className="text-secondary">{label}</dt>
          <dd className="tabular-nums">{count}</dd>
        </div>)}
      </dl>}
      <p className="pb-3 text-xs text-secondary">{readings}</p>
    </details>;
  }}</HubPanel>;
}

/** Mount the report only while open so closing it also stops any live requests. */
function ResourceReport({ title, children }: { title: string; children: ReactNode }) {
  const [open, toggle] = useState(false);
  return <div>
    <button type="button" className="resource-disclosure" aria-expanded={open} onClick={() => toggle(!open)}>
      <ChevronRight size={16} aria-hidden />{title}
    </button>
    {open && children}
  </div>;
}

export function MacResources({ fleet }: { fleet: FleetView }) {
  const computers = byComputer(fleet.hosts);
  const connected = computers.filter(macs => macs.some(mac => mac.connected)).length;
  const open = (mac: MacRow) => <Button hub variant="outline" size="sm" aria-label={`Open Mac ${mac.name}`}
    disabled={!fleet.canOpen || !mac.connected || mac.browserDisabled} onClick={mac.open}>Open Mac</Button>;
  const cards = (control?: (id: string) => ReactNode) => (
      <div className="grid grid-cols-1 gap-(--section-gap)">
        {computers.map(macs => macs.length > 1
          ? <ComputerCard key={macs[0].id} macs={macs} open={open} management={control} />
          : <MacCard key={macs[0].id} mac={macs[0]} management={control?.(macs[0].id)}>{open(macs[0])}</MacCard>)}
        {!fleet.hosts.length && <p className="px-(--card-inset) text-xs text-secondary">{fleet.role === 'admin' ? 'No Macs have been added to this fleet yet. Add one as shown under Devices.' : 'No Macs have been added to this fleet yet. Ask an administrator to add one.'}</p>}
      </div>
  );
  return (
    <div className="fleet-resources">
      <div className="fleet-page-header justify-between">
        <h2>Mac resources</h2>
        <span className="text-xs text-secondary">{connected} of {computers.length} connected</span>
      </div>
      {fleet.accounts && <FleetAvailability key={fleet.memberId} />}
      {fleet.accounts && fleet.role === 'admin'
        ? <MacOperations key={fleet.memberId}>{cards}</MacOperations> : cards()}
      {fleet.accounts && fleet.role === 'admin' && <div key={fleet.memberId} className="fleet-card resource-panel divide-y divide-separator">
        <ResourceReport title="Event history"><EventHistory /></ResourceReport>
        <ResourceReport title="Booking usage"><BookingUsage /></ResourceReport>
      </div>}
    </div>
  );
}
