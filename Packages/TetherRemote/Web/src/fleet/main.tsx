import './style.css';
import {
  Activity, ArrowLeft, Boxes, ChevronDown, CircleUserRound, KeyRound, ListChecks, LogOut, Radio,
  MonitorSmartphone, PanelLeft, Search, Settings, SlidersHorizontal, UserRound, UsersRound, Webhook,
} from 'lucide-react';
import type { LucideIcon } from 'lucide-react';
import { useCallback, useEffect, useLayoutEffect, useRef, useState, useSyncExternalStore } from 'react';
import { createPortal } from 'react-dom';
import { createRoot } from 'react-dom/client';
import { LiveStore } from '../lib/liveStore.ts';
import { Button } from './components/ui/button.tsx';
import { Input } from './components/ui/input.tsx';
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuTrigger } from './components/ui/dropdown-menu.tsx';
import { Tooltip, TooltipProvider } from './components/ui/tooltip.tsx';
import { Choice, SearchField } from './Filters.tsx';
import { destinations, roleName } from './dashboard.ts';
import type { Dashboard, Destination, FleetView, SettingsView } from './dashboard.ts';
import { Overview, WaitingSessions } from './Overview.tsx';
import { Sessions } from './Sessions.tsx';
import { TestBuild } from './TestBuild.tsx';
import { Runs } from './Runs.tsx';
import { Builds } from './Builds.tsx';
import { mountActivity } from './WatchActivity.tsx';

type Draw = (model: Dashboard) => void;
declare function connectFleetDashboard(draw: Draw, features: { buildReview: boolean; buildPicker: boolean }): void;
declare function connectSettingsDashboard(draw: Draw, features: { invitations: boolean }): void;

const current = new LiveStore<Dashboard>({ view: 'welcome', title: 'Tether fleet' });
const navigationIcons: Record<string, LucideIcon> = {
  '#sessions': Radio,
  '/': ArrowLeft, '#macs': MonitorSmartphone, '/#builds': Boxes, '/#runs': ListChecks, '#resources': Activity, '/account': Settings,
  '#profile': UserRound, '#team': UsersRound, '#defaults': SlidersHorizontal, '#tokens': KeyRound, '#hooks': Webhook,
};

function NavigationItem({ href, label, active, count }: Destination) {
  const Symbol = navigationIcons[href] ?? Settings;
  return (
    <a href={href} className="fleet-link" aria-current={active ? 'page' : undefined} title={label} aria-label={label}>
      <Symbol size={16} strokeWidth={1.85} aria-hidden /><span>{label}</span>
      {count !== undefined && <span className="ml-auto hidden text-xs tabular-nums opacity-70 md:block">{count}</span>}
    </a>
  );
}

function JumpTo({ links, onDismiss }: { links: Destination[]; onDismiss: () => void }) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [query, setQuery] = useState('');
  const [position, setPosition] = useState(0);
  const matches = links.filter(item => item.label.toLowerCase().includes(query.trim().toLowerCase()));
  const selected = Math.min(position, matches.length - 1);
  useLayoutEffect(() => {
    const popup = dialog.current!;
    popup.showModal();
    return () => popup.close();
  }, []);
  useLayoutEffect(() => {
    dialog.current?.querySelector('[aria-selected=true]')?.scrollIntoView({ block: 'nearest' });
  }, [selected]);
  function go(href: string) {
    onDismiss();
    location.assign(href);
  }
  return createPortal(<dialog ref={dialog} aria-label="Jump to" className="w-[min(440px,92vw)] border border-border p-0 text-foreground"
    onCancel={onDismiss} onClick={event => { if (event.target === event.currentTarget) onDismiss(); }}>
    <div className="flex items-center gap-2 border-b border-border px-3 py-2">
      <Search size={16} className="text-muted-foreground" aria-hidden />
      <Input aria-label="Find a page" placeholder="Jump to…" role="combobox" aria-expanded="true" aria-autocomplete="list"
        aria-controls="jump-results" aria-activedescendant={selected < 0 ? undefined : `jump-${selected}`} autoComplete="off"
        className="border-0 bg-transparent px-0 shadow-none focus-visible:ring-0" value={query}
        onChange={event => { setQuery(event.target.value); setPosition(0); }} onKeyDown={event => {
          if (event.nativeEvent.isComposing || !matches.length) return;
          if (event.key === 'Enter') {
            event.preventDefault();
            go(matches[selected].href);
          } else if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
            event.preventDefault();
            setPosition((selected + (event.key === 'ArrowDown' ? 1 : -1) + matches.length) % matches.length);
          }
        }} />
      <Button size="sm" variant="outline" aria-label="Close" onClick={onDismiss}>Esc</Button>
    </div>
    <div id="jump-results" role="listbox" aria-label="Pages" className="max-h-[55dvh] overflow-auto p-1.5">
      {matches.map(({ label, href }, index) => {
        const Symbol = navigationIcons[href] ?? Settings;
        return <div key={href} role="option" id={`jump-${index}`} aria-selected={index === selected}
          className="flex cursor-pointer items-center gap-2.5 rounded-md px-2.5 py-2 aria-selected:bg-accent"
          onPointerMove={() => setPosition(index)} onClick={() => go(href)}>
          <Symbol size={15} className="text-muted-foreground" aria-hidden />{label}
        </div>;
      })}
    </div>
    {!matches.length && <p className="px-4 pb-4 text-muted-foreground" role="status">No matching pages</p>}
  </dialog>, document.body);
}

function Sidebar({ model }: { model: FleetView | SettingsView }) {
  const links = destinations(model);
  const [searching, setSearching] = useState(false);
  const [compact, setCompact] = useState(() => {
    try { return localStorage.getItem('tether.fleet.compact') === 'true'; } catch { return false; }
  });
  useEffect(() => {
    try { localStorage.setItem('tether.fleet.compact', String(compact)); } catch {}
  }, [compact]);
  useEffect(() => {
    const shortcut = (event: KeyboardEvent) => {
      if (event.defaultPrevented || event.isComposing || event.altKey || event.shiftKey || !(event.metaKey || event.ctrlKey)
        || document.querySelector('dialog[open], [role="menu"]')) return;
      if (event.key.toLowerCase() === 'k') {
        event.preventDefault();
        if (!event.repeat) setSearching(true);
      } else if (event.key.toLowerCase() === 'b' && matchMedia('(min-width: 768px)').matches) {
        event.preventDefault();
        if (!event.repeat) setCompact(current => !current);
      }
    };
    addEventListener('keydown', shortcut);
    return () => removeEventListener('keydown', shortcut);
  }, []);
  const label = compact ? 'Expand Sidebar' : 'Collapse Sidebar';
  return (
    <div data-compact={compact} className="flex h-full min-w-0 flex-col gap-3">
      <button type="button" className="sr-only focus:not-sr-only focus:fixed focus:top-2 focus:left-2 focus:z-10 focus:rounded-lg focus:bg-popover focus:p-2"
        onClick={() => {
          const main = document.querySelector('main');
          if (!main) return;
          main.tabIndex = -1;
          main.focus({ preventScroll: true });
        }}>Skip to content</button>
      <div className="fleet-title flex min-w-0 items-center gap-1 px-1">
        <img className="fleet-brand shrink-0" src="/fleet-icon.png" width={24} height={24} alt="" />
        <div className="fleet-brand ml-1 min-w-0 flex-1">
          <h1 className="truncate text-sm font-semibold tracking-tight" title={model.title}>{model.title}</h1>
        </div>
        <Tooltip label={<>Jump to<kbd>{navigator.platform.startsWith('Mac') ? '⌘K' : 'Ctrl+K'}</kbd></>} side="bottom">
          <Button variant="ghost" size="icon" className="md:size-7" aria-label="Jump to"
            aria-keyshortcuts="Meta+k Control+k" onClick={() => setSearching(true)}><Search size={16} aria-hidden /></Button>
        </Tooltip>
        <div className="hidden md:block">
          <Tooltip label={<>{label}<kbd>{navigator.platform.startsWith('Mac') ? '⌘B' : 'Ctrl+B'}</kbd></>} side="right">
            <Button variant="ghost" size="icon-sm" aria-label={label} aria-expanded={!compact}
              onClick={() => setCompact(current => !current)}><PanelLeft size={16} aria-hidden /></Button>
          </Tooltip>
        </div>
        {model.view !== 'settings' && <div className="md:hidden"><AccountMenu model={model} mobile /></div>}
      </div>
      {searching && <JumpTo links={links} onDismiss={() => setSearching(false)} />}
      <div role="navigation" className="fleet-nav" aria-label={model.view === 'settings' ? 'Settings' : 'Workspace'}>
        {links.map(link => <NavigationItem key={link.href} {...link} />)}
      </div>
      <div className="mt-auto hidden min-w-0 border-t border-border pt-2 md:flex">
        {model.view === 'settings' ? <Identity model={model} /> : <AccountMenu model={model} />}
      </div>
    </div>
  );
}

function AccountMenu({ model, mobile = false }: { model: FleetView; mobile?: boolean }) {
  return <DropdownMenu modal={false}>
    <DropdownMenuTrigger render={<Button variant="ghost" size={mobile ? 'icon' : 'default'}
      className={mobile ? '' : 'fleet-account h-auto w-full px-1.5 py-1.5 text-foreground'}
      aria-label={mobile ? 'Account menu' : `Account menu for ${model.member}`} />}>
      {mobile ? <CircleUserRound size={19} aria-hidden /> : <><Identity model={model} /><ChevronDown size={14} aria-hidden /></>}
    </DropdownMenuTrigger>
    <DropdownMenuContent side={mobile ? 'bottom' : 'top'} align={mobile ? 'end' : 'start'}>
      <div className="mb-1 truncate border-b border-border px-2 py-1.5 text-xs text-muted-foreground">{model.member}</div>
      {model.accounts && <DropdownMenuItem onClick={() => location.assign('/account')}><Settings size={14} aria-hidden />Settings…</DropdownMenuItem>}
      <DropdownMenuItem onClick={model.leave}><LogOut size={14} aria-hidden />{model.accounts ? 'Sign Out' : 'Leave Fleet'}</DropdownMenuItem>
    </DropdownMenuContent>
  </DropdownMenu>;
}

function Identity({ model }: { model: FleetView | SettingsView }) {
  return (
    <span className="flex min-w-0 flex-1 items-center gap-2.5 text-left">
      <span className="grid size-7 shrink-0 place-items-center rounded-full bg-primary/12 text-xs font-semibold text-primary" aria-hidden>
        {Array.from(model.member.trim())[0]?.toUpperCase() || 'T'}
      </span>
      <span className="fleet-member min-w-0"><span className="block truncate font-medium">{model.member}</span>
        <span className="block text-[11px] text-secondary">{roleName(model.role)}</span>
      </span>
    </span>
  );
}

function Filter({ field, label, all }: { field: string; label: string; all?: string }) {
  const control = document.getElementById(field) as HTMLSelectElement | HTMLInputElement;
  const event = control instanceof HTMLInputElement ? 'input' : 'change';
  const subscribe = useCallback((notify: () => void) => {
    control.addEventListener(event, notify);
    return () => control.removeEventListener(event, notify);
  }, [control, event]);
  const value = useSyncExternalStore(subscribe, () => control.value);
  function update(next: string) {
    control.value = control instanceof HTMLInputElement && control.maxLength > 0 ? next.slice(0, control.maxLength) : next;
    control.dispatchEvent(new Event(event));
  }
  if (control instanceof HTMLInputElement) {
    return <SearchField className="basis-44" value={value} ariaLabel={label} placeholder={control.placeholder} onChange={update} />;
  }
  const options = Array.from(control.options, option => ({ value: option.value, label: option.value ? option.label : all || option.label, disabled: option.disabled }));
  return <Choice value={value} ariaLabel={label} options={options} onValueChange={update} />;
}

function Workspace({ fleet }: { fleet: FleetView }) {
  if (fleet.view === 'sessions') return createPortal(<Sessions fleet={fleet} />, document.getElementById('fleet-sessions')!);
  if (fleet.view === 'macs') return createPortal(<Overview fleet={fleet} />, document.getElementById('fleet-overview')!);
  if (fleet.view === 'resources') {
    return createPortal(<>
      <h2 className="text-lg font-semibold tracking-tight">Resources</h2>
      <div role="group" aria-label="Time range" className="inline-flex rounded-lg border border-border bg-muted p-0.5">
        {fleet.ranges.map(option => <Button key={option.value} size="sm" variant="ghost" aria-pressed={option.value === fleet.range}
          className="aria-pressed:bg-card aria-pressed:text-foreground aria-pressed:shadow-xs" disabled={option.disabled}
          onClick={() => fleet.setRange(option.value)}>{option.label}</Button>)}
      </div>
    </>, document.getElementById('resource-controls')!);
  }
  const runs = fleet.view === 'runs';
  const filters = createPortal(
    <div role="search" aria-label={runs ? 'Flow runs' : 'Builds'} className="flex flex-wrap items-center gap-2">
      {runs ? <>
        <Filter field="flow-name" label="Find a flow" />
        <Filter field="run-source" label="Source" all="All sources" />
        <Filter field="run-status" label="Run status" all="All statuses" />
        {document.getElementById('run-cause') && <Filter field="run-cause" label="Failure cause" all="All causes" />}
      </> : <>
        <Filter field="release-search" label="Find a build" />
        <Filter field="review-filter" label="Review status" all="All statuses" />
      </>}
    </div>, document.getElementById(runs ? 'run-controls' : 'build-controls')!,
  );
  if (!runs) {
    const waiting = document.getElementById('fleet-waiting');
    return <>
      {filters}
      {waiting && fleet.waiting.length > 0 && createPortal(<div className="mb-4"><WaitingSessions fleet={fleet} /></div>, waiting)}
      <Builds library={fleet.library} />
      {fleet.picker && createPortal(<TestBuild key={fleet.picker.id} picker={fleet.picker} />, document.getElementById('builds')!)}
    </>;
  }
  return <>{filters}{createPortal(<Runs results={fleet.runs} />, document.getElementById('run-results')!)}</>;
}

function Invitations({ items }: { items: NonNullable<SettingsView['invitations']> }) {
  const [confirming, setConfirming] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const list = document.getElementById('invitations');
  if (!list) return null;
  return createPortal(items.map(item => <li key={item.id} onKeyDown={event => {
    if (event.key === 'Escape' && confirming === item.id && !saving) {
      event.preventDefault();
      setConfirming(null);
      event.currentTarget.querySelector('button')?.focus();
    }
  }}>
    <div className="min-w-0 flex-1 basis-52">
      <div className="font-medium">{item.email}</div>
      <div className="detail">{item.detail}</div>
      {confirming === item.id && <p className="mt-1 text-xs text-error" role="status">This link will stop working.</p>}
    </div>
    <div className="actions">
      <Button size="sm" variant="outline" disabled={saving} aria-expanded={confirming === item.id}
        aria-label={`${confirming === item.id ? 'Cancel revocation' : 'Revoke invitation'} for ${item.email}`}
        onClick={() => setConfirming(confirming === item.id ? null : item.id)}>
        {confirming === item.id ? 'Cancel' : 'Revoke…'}
      </Button>
      {confirming === item.id && <Button size="sm" variant="outline" className="text-error" disabled={saving}
        aria-label={`Confirm revocation for ${item.email}`} onClick={async event => {
          setSaving(true);
          try {
            if (await item.revoke(event.currentTarget)) {
              setConfirming(null);
              if (!document.getElementById('team')?.hidden) {
                const target = items.length === 1 ? '#invite-form input' : '#pending-title';
                document.querySelector<HTMLElement>(target)?.focus();
              }
            }
          } finally { setSaving(false); }
        }}>Revoke</Button>}
    </div>
  </li>), list);
}

function DashboardApp() {
  const model = useSyncExternalStore(current.subscribe, current.getSnapshot);
  const entry = model.view === 'welcome' || model.view === 'access';
  useLayoutEffect(() => {
    document.body.dataset.dashboard = entry ? 'entry' : 'workspace';
    return () => { delete document.body.dataset.dashboard; };
  }, [entry]);
  if (entry) return <div className="flex flex-col items-center gap-3">
    <img src="/fleet-icon.png" width={36} height={36} alt="" />
    <h1 className="text-center text-xl font-semibold">{model.title}</h1>
    {model.view === 'access' && <a href="/" className="text-xs text-accent-text">Back to Fleet</a>}
  </div>;
  return <TooltipProvider delay={400}>
    <Sidebar model={model} />
    {model.view === 'settings' && !!model.invitations?.length && <Invitations items={model.invitations} />}
    {model.view !== 'settings' && <Workspace key={model.memberId} fleet={model} />}
  </TooltipProvider>;
}

const shell = document.getElementById('fleet-shell');
const activity = document.getElementById('watch-activity');
if (activity) mountActivity(activity);
if (shell) {
  const draw: Draw = model => current.set(model);
  if (document.body.classList.contains('account')) connectSettingsDashboard(draw, { invitations: true });
  else connectFleetDashboard(draw, { buildReview: true, buildPicker: true });
  createRoot(shell).render(<DashboardApp />);
}
