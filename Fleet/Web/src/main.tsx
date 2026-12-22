import './style.css';
import { initializeTheme } from './theme.ts';
import { Popover } from '@base-ui/react/popover';
import {
  Activity, ArrowLeft, Boxes, ChevronDown, CircleUserRound, Keyboard, KeyRound, ListChecks, LogOut, Radio,
  MonitorSmartphone, PanelLeft, RefreshCw, Search, Settings, SlidersHorizontal, Star, UserRound, UsersRound, Webhook, X,
} from 'lucide-react';
import type { LucideIcon } from 'lucide-react';
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, useSyncExternalStore } from 'react';
import { createPortal } from 'react-dom';
import { createRoot } from 'react-dom/client';
import { LiveStore } from '../../../Packages/TetherWebShared/liveStore.ts';
import { Button } from './components/ui/button.tsx';
import { Input } from './components/ui/input.tsx';
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuTrigger } from './components/ui/dropdown-menu.tsx';
import { Tooltip, TooltipProvider } from './components/ui/tooltip.tsx';
import { Choice, FilterShortcuts, SearchField } from './Filters.tsx';
import { recoverListFocus } from './listKeys.ts';
import { SidebarResize } from './SidebarResize.tsx';
import { Keys, ShortcutGuide } from './ShortcutGuide.tsx';
import { pageKey } from './shortcuts.ts';
import { commands, destinations, navigationNames, roleName } from './dashboard.ts';
import type { Dashboard, Destination, FleetView, SettingsView } from './dashboard.ts';
import { MacResources, Overview, WaitingSessions } from './Overview.tsx';
import { SessionReminder, Sessions } from './Sessions.tsx';
import { TestBuild } from './TestBuild.tsx';
import { Runs } from './Runs.tsx';
import { Builds } from './Builds.tsx';
import { Members } from './Members.tsx';
import { Tokens } from './Tokens.tsx';
import { Webhooks } from './Webhooks.tsx';
import { Profile } from './Profile.tsx';
import { mountActivity } from './WatchActivity.tsx';
import { installHubLink } from './hubLink.ts';
import { HubBanner } from './HubStatus.tsx';
import { pathLink } from './routeLinks.ts';
import { keepDialogOpeners } from './dialogFocus.ts';

type Draw = (model: Dashboard) => void;
declare function connectFleetDashboard(draw: Draw, features: { buildReview: boolean; buildPicker: boolean }): void;
declare function connectSettingsDashboard(draw: Draw, features: { profile: boolean; invitations: boolean; disconnectGrace: boolean; members: boolean; tokens: boolean; hooks: boolean }): void;

// Every request below tells the pages, in one place, when the hub does not answer.
installHubLink();

const current = new LiveStore<Dashboard>({ view: 'welcome', title: 'Tether fleet' });
const navigationIcons: Record<string, LucideIcon> = {
  refresh: RefreshCw, clear: SlidersHorizontal, keyboard: Keyboard, star: Star,
  '#sessions': Radio,
  '/': ArrowLeft, '#macs': MonitorSmartphone, '/#builds': Boxes, '/#runs': ListChecks, '#resources': Activity, '/account': Settings,
  '#profile': UserRound, '#team': UsersRound, '#defaults': SlidersHorizontal, '#tokens': KeyRound, '#hooks': Webhook,
};

function NavigationItem({ href, label, active, count, compact }: Destination & { compact: boolean }) {
  const Symbol = navigationIcons[href] ?? Settings;
  return (
    <a href={href} className="fleet-link" aria-current={active ? 'page' : undefined} {...navigationNames(label, compact)}>
      <Symbol size={16} strokeWidth={1.85} aria-hidden /><span>{label}</span>
      {count !== undefined && <span className="ml-auto hidden text-xs tabular-nums opacity-70 md:block">{count}</span>}
    </a>
  );
}

function JumpTo({ model, onDismiss, showShortcuts, enabled }: {
  model: FleetView | SettingsView; onDismiss: () => void; showShortcuts: () => void; enabled: boolean;
}) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [query, setQuery] = useState('');
  const matches = useMemo(() => commands(model, query, showShortcuts), [model, query, showShortcuts]);
  const [selection, select] = useState<string | null>(null);
  const selected = selection === null && matches.length ? 0 : matches.findIndex(item => item.key === selection);
  useLayoutEffect(() => {
    if (selection === null) select(matches[0]?.key ?? '');
  }, [matches, selection]);
  useLayoutEffect(() => {
    const popup = dialog.current!;
    popup.showModal();
    return () => popup.close();
  }, []);
  useLayoutEffect(() => {
    dialog.current?.querySelector('[aria-selected=true]')?.scrollIntoView({ block: 'nearest' });
  }, [selected, query]);
  function go(index: number) {
    if (index < 0) return;
    onDismiss();
    matches[index].run();
  }
  return createPortal(<dialog ref={dialog} aria-label="Jump to" className="w-[min(720px,92vw)] border border-border p-0 text-foreground"
    onCancel={onDismiss} onClick={event => { if (event.target === event.currentTarget) onDismiss(); }}>
    <div className="flex items-center gap-2 border-b border-border px-3 py-2">
      <Search size={16} className="text-muted-foreground" aria-hidden />
      <Input aria-label="Search commands" placeholder="Search or run a command…" role="combobox" aria-expanded="true" aria-autocomplete="list"
        aria-controls="jump-results" aria-activedescendant={selected < 0 ? undefined : `jump-${selected}`} autoComplete="off"
        className="border-0 bg-transparent px-0 shadow-none focus-visible:ring-0" value={query}
        onChange={event => { setQuery(event.target.value); select(null); }} onKeyDown={event => {
          if (event.nativeEvent.isComposing || !matches.length) return;
          if (event.key === 'Enter') {
            event.preventDefault();
            if (!event.repeat) go(selected);
          } else if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
            event.preventDefault();
            const next = event.key === 'ArrowDown' ? selected + 1 : (selected < 0 ? 0 : selected) - 1;
            select(matches[(next + matches.length) % matches.length].key);
          }
        }} />
      <Button size="sm" variant="outline" aria-label="Close" onClick={onDismiss}>Esc</Button>
    </div>
    <div id="jump-results" role="listbox" aria-label="Commands" className="max-h-[min(400px,55dvh)] overflow-auto p-1.5">
      {matches.map(({ key, label, icon, group, detail }, index) => {
        const Symbol = navigationIcons[icon] ?? Settings;
        const shortcut = pageKey(key);
        return <div key={key} role="presentation">
          {group !== matches[index - 1]?.group && <div aria-hidden className="px-2.5 py-1.5 text-xs font-medium text-muted-foreground">{group}</div>}
          <div role="option" id={`jump-${index}`} aria-selected={index === selected}
            className="flex cursor-pointer items-center gap-2.5 rounded-lg px-2.5 py-2 aria-selected:bg-accent"
            onPointerMove={event => { if (event.pointerType === 'mouse' && (event.movementX || event.movementY)) select(key); }} onClick={() => go(index)}>
            <span className="sr-only">{group}: </span><Symbol size={15} className="shrink-0 text-muted-foreground" aria-hidden />
            <span className="min-w-0 wrap-anywhere">{label}</span>
            {enabled && (shortcut || key === 'keyboard') && <span className="ml-auto"><Keys keys={shortcut ? ['G', shortcut] : ['?']} /></span>}
            {detail && <span className="ml-auto max-w-1/2 text-right text-xs wrap-anywhere text-muted-foreground">{detail}</span>}
          </div>
        </div>;
      })}
    </div>
    {selected < 0 && <p className="px-4 pb-4 text-muted-foreground" role="status">{matches.length ? 'Choose a result to continue' : 'No matching commands'}</p>}
  </dialog>, document.body);
}

function Sidebar({ model, enabled, toggle }: { model: FleetView | SettingsView; enabled: boolean; toggle: (value: boolean) => void }) {
  const links = destinations(model);
  const settings = links.find(link => link.href === '/account');
  const [searching, setSearching] = useState(false);
  const [help, setHelp] = useState(false);
  const showShortcuts = useCallback(() => setHelp(true), []);
  const [compact, setCompact] = useState(() => {
    try { return localStorage.getItem('tether.fleet.compact') === 'true'; } catch { return false; }
  });
  useEffect(() => {
    try { localStorage.setItem('tether.fleet.compact', String(compact)); } catch {}
  }, [compact]);
  useEffect(() => {
    const shortcut = (event: KeyboardEvent) => {
      if (event.defaultPrevented || event.isComposing || event.altKey || event.shiftKey || !(event.metaKey || event.ctrlKey)
        || document.querySelector('dialog[open], [role="menu"], [role="dialog"], [role="alertdialog"]')) return;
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
    <aside aria-label="Fleet" data-compact={compact} className="flex h-full min-w-0 flex-col gap-3">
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
        <div className={compact ? "hidden md:order-first md:block" : "hidden md:block"}>
          <Tooltip label={<>{label}<kbd>{navigator.platform.startsWith('Mac') ? '⌘B' : 'Ctrl+B'}</kbd></>} side="right">
            <Button variant="ghost" size="icon-sm" aria-label={label} aria-expanded={!compact}
              onClick={() => setCompact(current => !current)}><PanelLeft size={16} aria-hidden /></Button>
          </Tooltip>
        </div>
        <div className="md:hidden"><AccountMenu model={model} enabled={enabled} showShortcuts={showShortcuts} mobile /></div>
      </div>
      {searching && <JumpTo model={model} onDismiss={() => setSearching(false)} enabled={enabled} showShortcuts={showShortcuts} />}
      <ShortcutGuide links={links} workspace={model.view !== 'settings'} open={help} show={showShortcuts}
        close={() => setHelp(false)} enabled={enabled} toggle={toggle} />
      <div role="navigation" className="fleet-nav" aria-label={model.view === 'settings' ? 'Settings' : 'Workspace'}>
        {links.filter(link => link !== settings).map(link => <NavigationItem key={link.href} {...link} compact={compact} />)}
      </div>
      {model.view !== 'settings' && <SessionReminder sessions={model.sessions} />}
      <div className="mt-auto hidden min-w-0 flex-col gap-2 md:flex">
        <div className="flex min-w-0 border-t border-border pt-2">
          <AccountMenu model={model} enabled={enabled} showShortcuts={showShortcuts} compact={compact} />
        </div>
      </div>
      <SidebarResize />
    </aside>
  );
}

function AccountMenu({ model, enabled, showShortcuts, mobile = false, compact = false }: {
  model: FleetView | SettingsView; enabled: boolean; showShortcuts: () => void; mobile?: boolean; compact?: boolean;
}) {
  const accounts = model.view === 'settings' || model.accounts;
  return <DropdownMenu modal={false}>
    <DropdownMenuTrigger render={<Button variant="ghost" size={mobile ? 'icon' : 'default'}
      className={mobile ? '' : 'fleet-account h-auto w-full px-1.5 py-1.5 text-foreground'}
      aria-label={mobile ? 'Account menu' : compact ? `Account menu for ${model.member}` : undefined} />}>
      {mobile ? <CircleUserRound size={19} aria-hidden /> : <><Identity model={model} /><ChevronDown size={14} aria-hidden /></>}
    </DropdownMenuTrigger>
    <DropdownMenuContent side={mobile ? 'bottom' : 'top'} align={mobile ? 'end' : 'start'}>
      <div className="mb-1 truncate border-b border-border px-2 py-1.5 text-xs text-muted-foreground">{model.member}</div>
      {model.view !== 'settings' && model.accounts && <DropdownMenuItem onClick={() => location.assign('/account')}><Settings size={14} aria-hidden />Settings…</DropdownMenuItem>}
      <DropdownMenuItem onClick={showShortcuts} aria-keyshortcuts={enabled ? '?' : undefined}>
        <Keyboard size={14} aria-hidden />Keyboard shortcuts
        {enabled && <span className="ml-auto" aria-hidden><Keys keys={['?']} /></span>}
      </DropdownMenuItem>
      {model.leave && <DropdownMenuItem onClick={model.leave}><LogOut size={14} aria-hidden />{accounts ? 'Sign Out' : 'Leave Fleet'}</DropdownMenuItem>}
    </DropdownMenuContent>
  </DropdownMenu>;
}

function Identity({ model }: { model: FleetView | SettingsView }) {
  return (
    <span className="flex min-w-0 flex-1 items-center gap-2.5 text-left">
      <span className="grid size-7 shrink-0 place-items-center rounded-full bg-ring/5 text-xs font-semibold text-accent-text" aria-hidden>
        {Array.from(model.member.trim())[0]?.toUpperCase() || 'T'}
      </span>
      <span className="fleet-member min-w-0"><span className="block truncate font-medium">{model.member}</span>
        <span className="block text-[11px] text-secondary">{roleName(model.role)}</span>
      </span>
    </span>
  );
}

function useFilter(field: string) {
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
  return { control, value, update };
}

function Filter({ field, label, all }: { field: string; label: string; all?: string }) {
  const { control, value, update } = useFilter(field);
  if (control instanceof HTMLInputElement) {
    return <SearchField className={field === 'run-context' ? 'basis-72' : 'basis-44'} shortcut={field !== 'run-context'}
      value={value} ariaLabel={label} placeholder={control.placeholder} onChange={update} />;
  }
  const options = Array.from(control.options, option => ({ value: option.value, label: option.value ? option.label : all || option.label, disabled: option.disabled }));
  return <Choice value={value} ariaLabel={label} options={options} onValueChange={update} />;
}

const runFilters = [
  { field: 'run-source', label: 'Source', all: 'All sources' },
  { field: 'run-status', label: 'Run status', all: 'All statuses' },
  { field: 'run-cause', label: 'Run failure cause', all: 'Any run cause' },
  { field: 'flow-cause', label: 'Flow failure cause', all: 'Any flow cause' },
  { field: 'run-patch', label: 'Selector patches', all: 'Any patch status' },
  { field: 'run-flaky', label: 'Flaky flows', all: 'Any stability' },
];

function ActiveFilter({ field, label, restore }: { field: string; label: string; restore: () => void }) {
  const { control, value, update } = useFilter(field);
  if (!value || !(control instanceof HTMLSelectElement)) return null;
  const option = control.selectedOptions[0]?.label;
  return <Button variant="outline" size="sm" aria-label={`Remove filter: ${label} · ${option}`}
    onClick={() => { update(''); restore(); }}>
    {option}<X size={12} aria-hidden />
  </Button>;
}

function RunFilters() {
  const trigger = useRef<HTMLButtonElement>(null);
  const fields = runFilters.filter(({ field }) => document.getElementById(field));
  return <>
    <Popover.Root>
      <Popover.Trigger ref={trigger} render={<Button variant="outline" />}>
        <SlidersHorizontal size={14} aria-hidden />Filters
      </Popover.Trigger>
      <Popover.Portal>
        <Popover.Positioner align="end" sideOffset={6} className="z-50">
          <Popover.Popup className="w-72 max-w-[92vw] max-h-[var(--available-height)] overflow-y-auto rounded-lg border border-border bg-popover p-3 text-popover-foreground shadow-lg outline-none">
            <div className="mb-2 flex items-center justify-between">
              <Popover.Title className="text-sm font-medium">Filter runs</Popover.Title>
              <Popover.Close render={<Button variant="ghost" size="icon-sm" aria-label="Close filters" />}><X size={14} aria-hidden /></Popover.Close>
            </div>
            <div className="grid gap-1.5">
              {fields.map(item => <div key={item.field} className="grid gap-1">
                <span className="text-xs text-secondary">{item.label}</span>
                <Filter {...item} />
              </div>)}
            </div>
          </Popover.Popup>
        </Popover.Positioner>
      </Popover.Portal>
    </Popover.Root>
    {fields.map(item => <ActiveFilter key={item.field} {...item} restore={() => trigger.current?.focus()} />)}
  </>;
}

function Workspace({ fleet }: { fleet: FleetView }) {
  const lastControl = useRef<HTMLElement | null>(null);
  useLayoutEffect(() => {
    const remember = (event: FocusEvent) => {
      const target = event.target;
      lastControl.current = target instanceof HTMLElement && target.dataset.listKey && !target.closest('dialog') ? target : null;
    };
    document.addEventListener('focusin', remember);
    return () => {
      lastControl.current = null;
      document.removeEventListener('focusin', remember);
    };
  }, [fleet.view]);
  useLayoutEffect(() => {
    const previous = lastControl.current;
    if (previous && !previous.isConnected) {
      lastControl.current = null;
      recoverListFocus(previous);
    }
  });
  if (fleet.view === 'sessions') return createPortal(<Sessions fleet={fleet} />, document.getElementById('fleet-sessions')!);
  if (fleet.view === 'macs') return createPortal(<Overview key={fleet.memberId} fleet={fleet} />, document.getElementById('fleet-overview')!);
  if (fleet.view === 'resources') {
    return createPortal(<>
      <MacResources fleet={fleet} />
      <h2 className="text-base font-semibold">Usage history</h2>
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
        {document.getElementById('run-context') && <Filter field="run-context" label="Find runs by branch, commit, app, author or ID" />}
        <RunFilters key={fleet.runs && 'run' in fleet.runs ? 'detail' : 'list'} />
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

function DisconnectGrace({ policy }: { policy: NonNullable<SettingsView['grace']> }) {
  const [seconds, setSeconds] = useState(String(policy.seconds));
  const [pending, setPending] = useState(false);
  const container = document.getElementById('disconnect-controls');
  if (!container) return null;
  async function save(button: HTMLButtonElement, value: number | null) {
    setPending(true);
    try { await policy.save(button, value); } finally { setPending(false); }
  }
  return createPortal(<form className="row" onSubmit={event => {
    event.preventDefault();
    if (!pending && Number(seconds) !== policy.seconds) void save(event.currentTarget.querySelector('button')!, Number(seconds));
  }}>
    <label className="flex flex-col gap-1 text-xs font-medium">Grace period (seconds)
      <Input type="number" min={10} max={86400} step={1} required disabled={pending} value={seconds}
        aria-describedby="disconnect-help disconnect-default" onChange={event => setSeconds(event.target.value)} />
    </label>
    <Button type="submit" disabled={pending || Number(seconds) === policy.seconds}>Save</Button>
    {policy.custom && <Button variant="ghost" disabled={pending} onClick={event => void save(event.currentTarget, null)}>Use hub default</Button>}
  </form>, container);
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
      {confirming === item.id && <p className="mt-1 text-xs text-error" role="status">This link will stop working.{item.reset && ' The current password and tokens won’t change.'}</p>}
    </div>
    <div className="actions">
      <Button size="sm" variant="outline" disabled={saving} aria-expanded={confirming === item.id}
        aria-label={`${confirming === item.id ? 'Cancel revocation' : item.reset ? 'Revoke password reset link' : 'Revoke invitation'} for ${item.email}`}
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
  const [enabled, setEnabled] = useState(() => {
    try { return localStorage.getItem('tether.fleet.characterShortcuts') !== 'false'; } catch { return true; }
  });
  function toggle(value: boolean) {
    setEnabled(value);
    try { localStorage.setItem('tether.fleet.characterShortcuts', String(value)); } catch {}
  }
  const entry = model.view === 'welcome' || model.view === 'access';
  useLayoutEffect(() => {
    document.body.dataset.dashboard = entry ? 'entry' : 'workspace';
    return () => { delete document.body.dataset.dashboard; };
  }, [entry]);
  if (entry) return <section aria-label="Tether fleet" className="flex flex-col items-center gap-3">
    <img src="/fleet-icon.png" width={36} height={36} alt="" />
    <h1 className="text-center text-xl font-semibold">{model.title}</h1>
    {model.view === 'access' && <a href="/" className="text-xs text-accent-text">Back to Fleet</a>}
    <HubBanner />
  </section>;
  return <TooltipProvider delay={400}>
    <Sidebar model={model} enabled={enabled} toggle={toggle} />
    <HubBanner />
    {model.view === 'settings' && model.profile && <Profile key={model.profile.id} settings={model.profile} />}
    {model.view === 'settings' && model.grace && <DisconnectGrace key={`${model.grace.seconds}:${model.grace.custom}`} policy={model.grace} />}
    {model.view === 'settings' && !!model.invitations?.length && <Invitations items={model.invitations} />}
    {model.view === 'settings' && !!model.members?.length && <Members members={model.members} />}
    {model.view === 'settings' && model.tokens && <Tokens key={`${model.tokens.owner}:${model.tokens.role}`} settings={model.tokens} />}
    {model.view === 'settings' && model.hooks && <Webhooks key={model.hooks.owner} request={model.hooks.request} />}
    {model.view !== 'settings' && <FilterShortcuts value={enabled}><Workspace key={model.memberId} fleet={model} /></FilterShortcuts>}
  </TooltipProvider>;
}

const shell = document.getElementById('fleet-shell');
const activity = document.getElementById('watch-activity');
if (shell || activity) initializeTheme();
if (activity) mountActivity(activity);
if (shell) {
  keepDialogOpeners();
  if (!document.body.classList.contains('account')) {
    const openLink = () => {
      const link = pathLink(location.hash);
      if (link) location.replace(link);
    };
    openLink();
    addEventListener('hashchange', openLink);
  }
  const draw: Draw = model => current.set(model);
  if (document.body.classList.contains('account')) connectSettingsDashboard(draw, { profile: true, invitations: true, disconnectGrace: true, members: true, tokens: true, hooks: true });
  else connectFleetDashboard(draw, { buildReview: true, buildPicker: true });
  createRoot(shell).render(<DashboardApp />);
}
