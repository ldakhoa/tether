import './style.css';
import { MemberPicture, MenuPicture } from './MemberPicture.tsx';
import { EmailChanges } from './EmailChanges.tsx';
import { DeviceGlyphLight } from '../../../Packages/TetherWebShared/DeviceGlyph.tsx';
import { initializeTheme } from './theme.ts';
import { Tooltip as Rail } from '@base-ui/react/tooltip';
import type { CSSProperties, ReactNode } from 'react';
import { Popover } from '@base-ui/react/popover';
import {
  Activity, ArrowLeft, Boxes, ChevronDown, ChevronRight, Keyboard, KeyRound, ListChecks, LogOut, Radio,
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
import { Choice, FilterShortcuts, FilterTabs, SearchField } from './Filters.tsx';
import { recoverListFocus } from './listKeys.ts';
import { SidebarResize } from './SidebarResize.tsx';
import { Keys, ShortcutGuide } from './ShortcutGuide.tsx';
import { pageKey } from './shortcuts.ts';
import { commands, destinations, navigationNames, roleName } from './dashboard.ts';
import type { Dashboard, Destination, FleetView, SettingsView } from './dashboard.ts';
import { MacResources, Overview, WaitingSessions } from './Overview.tsx';
import { SessionReminder, Sessions } from './Sessions.tsx';
import { WorkspaceSearch } from './WorkspaceSearch.tsx';
import { TestBuild } from './TestBuild.tsx';
import { Runs } from './Runs.tsx';
import { Builds } from './Builds.tsx';
import { HubAdministration } from './HubAdministration.tsx';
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
declare function connectFleetDashboard(draw: Draw, features: { buildReview: boolean; buildPicker: boolean; search: boolean; pendingRunFilters: boolean }): void;
declare function connectSettingsDashboard(draw: Draw, features: { profile: boolean; invitations: boolean; disconnectGrace: boolean; members: boolean; tokens: boolean; hooks: boolean; hub: boolean }): void;

// Every request below tells the pages, in one place, when the hub does not answer.
installHubLink();

const current = new LiveStore<Dashboard>({ view: 'welcome', title: 'Tether fleet' });
const navigationIcons: Record<string, LucideIcon> = {
  refresh: RefreshCw, clear: SlidersHorizontal, keyboard: Keyboard, star: Star,
  '#sessions': Radio,
  '/': ArrowLeft, '#macs': MonitorSmartphone, '/#builds': Boxes, '/#runs': ListChecks, '#resources': Activity, '/account': Settings,
  '#hub': Settings, '#profile': UserRound, '#team': UsersRound, '#defaults': SlidersHorizontal, '#tokens': KeyRound, '#hooks': Webhook,
};

type RailHandle = Rail.Handle<ReactNode>;

function NavigationItem({ href, label, active, count, rail, enabled, compact, openList }: Destination & {
  rail: RailHandle; enabled: boolean; compact: boolean; openList?: FleetView['openList'];
}) {
  const Symbol = navigationIcons[href] ?? Settings;
  const shortcut = enabled && pageKey(href);
  const { title, ...names } = navigationNames(label, compact);
  const link = (
    <a href={href} className="fleet-link" aria-current={active ? 'page' : undefined} {...names}
      onClick={event => {
        if (event.defaultPrevented || event.button || event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
        if (openList?.(href)) event.preventDefault();
        if (href.includes('#')) window.scrollTo(0, 0);
      }}>
      <Symbol size={16} strokeWidth={1.85} aria-hidden /><span>{label}</span>
      {count !== undefined && <span className="ml-auto hidden text-xs tabular-nums opacity-70 md:block">{count}</span>}
    </a>
  );

  return <Rail.Trigger handle={rail} disabled={!compact} delay={0} closeDelay={90} render={link}
    payload={<><span>{title ?? label}</span>{shortcut && <Keys keys={['G', shortcut]} />}</>} />;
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
    const row = dialog.current?.querySelector<HTMLElement>('[aria-selected=true]');
    if (!row) return;
    row.scrollIntoView({ block: 'nearest' });
    const list = row.closest<HTMLElement>('[role=listbox]')!;
    const position = () => {
      list.style.setProperty('--row-y', row.offsetTop + 'px');
      list.style.setProperty('--row-height', row.offsetHeight + 'px');
    };
    position();
    const observer = new ResizeObserver(position);
    observer.observe(row);
    return () => observer.disconnect();
  }, [selected, query]);
  function go(index: number) {
    if (index < 0) return;
    onDismiss();
    matches[index].run();
  }
  return createPortal(<dialog ref={dialog} aria-label="Jump to" className="command-menu w-[min(720px,92vw)] p-0 text-foreground"
    onCancel={onDismiss} onClick={event => { if (event.target === event.currentTarget) onDismiss(); }}>
    <div className="command-field flex items-center gap-2">
      <Input aria-label="Search commands" placeholder="Type a command or search…" role="combobox" aria-expanded="true" aria-autocomplete="list"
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
      <Button size="icon-sm" variant="ghost" aria-label={query ? 'Clear search' : 'Close'}
        onClick={() => {
          if (!query) return onDismiss();
          setQuery('');
          select(null);
          dialog.current?.querySelector('input')?.focus();
        }}><X size={15} aria-hidden /></Button>
    </div>
    <div id="jump-results" role="listbox" aria-label="Commands" className="relative max-h-[min(400px,55dvh)] overflow-auto px-1.5 pb-1.5">
      {selected >= 0 && <div className="command-highlight" aria-hidden />}
      {matches.map(({ key, label, icon, group, detail }, index) => {
        const Symbol = navigationIcons[icon] ?? Settings;
        const shortcut = pageKey(key);
        return <div key={key} role="presentation">
          {group !== matches[index - 1]?.group && <div aria-hidden className="px-3 py-2 text-xs font-medium text-muted-foreground">{group}</div>}
          <div role="option" id={`jump-${index}`} aria-selected={index === selected}
            className="relative flex min-h-[42px] cursor-pointer items-center gap-2.5 rounded-lg px-3 py-2"
            onPointerMove={event => { if (event.pointerType === 'mouse' && (event.movementX || event.movementY)) select(key); }} onClick={() => go(index)}>
            <span className="sr-only">{group}: </span><Symbol size={15} className={index === selected ? "shrink-0" : "shrink-0 text-muted-foreground"} aria-hidden />
            <span className="min-w-0 wrap-anywhere">{label}</span>
            {enabled && (shortcut || key === 'keyboard') && <span className="ml-auto"><Keys keys={shortcut ? ['G', shortcut] : ['?']} /></span>}
            {detail && <span className="ml-auto max-w-1/2 text-right text-xs wrap-anywhere text-muted-foreground">{detail}</span>}
          </div>
        </div>;
      })}
      {selected < 0 && <p className="px-4 py-4 text-muted-foreground" role="status">{matches.length ? 'Choose a result to continue' : 'No matching commands'}</p>}
    </div>
  </dialog>, document.body);
}

const wideLayout = matchMedia('(min-width: 768px)');
function subscribeLayout(notify: () => void) {
  wideLayout.addEventListener('change', notify);
  return () => wideLayout.removeEventListener('change', notify);
}

function Sidebar({ model, enabled, toggle }: { model: FleetView | SettingsView; enabled: boolean; toggle: (value: boolean) => void }) {
  const links = destinations(model);
  const wide = useSyncExternalStore(subscribeLayout, () => wideLayout.matches);
  const tabBar = !wide;
  const pages = links.filter(link => link.href !== '/account' && !(tabBar && link.href === '/'));
  const [searching, setSearching] = useState(false);
  const [accountOpen, setAccountOpen] = useState(false);
  function openSearch() {
    if (model.view === 'search') document.getElementById('workspace-query')?.focus();
    else location.assign('/#search');
  }
  const [help, setHelp] = useState(false);
  const showShortcuts = useCallback(() => setHelp(true), []);
  const [collapsed, setCollapsed] = useState(() => {
    try { return localStorage.getItem('tether.fleet.compact') === 'true'; } catch { return false; }
  });
  const [dragCollapsed, setDragCollapsed] = useState<boolean | null>(null);
  const compact = wide && (dragCollapsed ?? collapsed);
  const sidebar = useRef<HTMLElement>(null);
  const collapse = useCallback(() => {
    sidebar.current?.setAttribute('data-sliding', '');
    setCollapsed(current => !current);
  }, []);
  function preview(next: boolean | null) {
    if ((next ?? collapsed) !== compact) sidebar.current?.setAttribute('data-sliding', '');
    setDragCollapsed(next);
  }
  function commit(next: boolean) {
    if (next !== compact) sidebar.current?.setAttribute('data-sliding', '');
    setDragCollapsed(null);
    setCollapsed(next);
  }
  useLayoutEffect(() => {
    if (!wide) sidebar.current?.removeAttribute('data-sliding');
    const timer = setTimeout(() => sidebar.current?.removeAttribute('data-sliding'), 550);
    return () => clearTimeout(timer);
  }, [compact, wide]);
  useEffect(() => {
    try { localStorage.setItem('tether.fleet.compact', String(collapsed)); } catch {}
  }, [collapsed]);
  useEffect(() => {
    const shortcut = (event: KeyboardEvent) => {
      if (event.defaultPrevented || event.isComposing || event.altKey || event.shiftKey || !(event.metaKey || event.ctrlKey)
        || document.querySelector('[role="menu"], [role="dialog"], [role="alertdialog"]')) return;
      const dialog = document.querySelector('dialog[open]');
      if (event.key.toLowerCase() === 'f') {
        const local = (dialog ?? document).querySelector<HTMLInputElement>('#workspace-query, [data-list-search="main"][aria-keyshortcuts]');
        if (!local?.getClientRects().length) return;
        event.preventDefault();
        local.focus();
        local.select();
      } else if (dialog) return;
      else if (event.key.toLowerCase() === 'k') {
        event.preventDefault();
        if (!event.repeat) setSearching(true);
      } else if (event.key.toLowerCase() === 'b' && wideLayout.matches) {
        event.preventDefault();
        if (!event.repeat) collapse();
      }
    };
    addEventListener('keydown', shortcut);
    return () => removeEventListener('keydown', shortcut);
  }, [collapse]);
  const [handle] = useState(() => Rail.createHandle<ReactNode>());
  const label = compact ? 'Expand Sidebar' : 'Collapse Sidebar';
  return (
    <aside ref={sidebar} aria-label="Fleet" data-compact={compact} className="flex h-full min-w-0 flex-col gap-3">
      <button type="button" className="sr-only focus:not-sr-only focus:fixed focus:top-2 focus:left-2 focus:z-10 focus:rounded-lg focus:bg-popover focus:p-2"
        onClick={() => {
          const main = document.querySelector('main');
          if (!main) return;
          main.tabIndex = -1;
          main.focus({ preventScroll: true });
        }}>Skip to content</button>
      {model.view !== 'settings' && <h1 className="sr-only">{model.title}</h1>}
      <div className="fleet-title flex min-w-0 items-center gap-1">
        <AccountMenu model={model} enabled={enabled} showShortcuts={showShortcuts} rail={handle} compact={compact} onOpenChange={setAccountOpen} />
        <Rail.Trigger handle={handle} delay={compact ? 0 : 400} closeDelay={90} payload={<><span>Search</span>{enabled && <kbd>/</kbd>}</>}
          render={<Button variant="ghost" size="icon" className="fleet-jump" aria-label="Search" aria-current={model.view === 'search' ? 'page' : undefined}
            aria-keyshortcuts={enabled ? '/' : undefined} onClick={openSearch}><Search size={15} aria-hidden /></Button>} />
        <div className="fleet-toggle hidden md:block">
          <Rail.Trigger handle={handle} delay={compact ? 0 : 400} closeDelay={90} payload={<><span>{label}</span><kbd>{navigator.platform.startsWith('Mac') ? '⌘B' : 'Ctrl+B'}</kbd></>}
            render={<Button variant="ghost" size="icon-sm" aria-label={label} aria-expanded={!compact}
              onClick={collapse}><PanelLeft size={16} aria-hidden /></Button>} />
        </div>
      </div>
      <Rail.Root handle={handle} disabled={searching || help || accountOpen} disableHoverablePopup>
        {({ payload }) => (
          <Rail.Portal>
            <Rail.Positioner side={compact ? 'right' : 'bottom'} sideOffset={compact ? 10 : 6} className="fleet-rail-tip pointer-events-none z-50">
              <Rail.Popup className="fleet-rail-popup overflow-hidden rounded-lg border border-border bg-popover text-xs font-medium whitespace-nowrap text-foreground shadow-lg">
                <Rail.Viewport className="relative">
                  <span className="rail-label flex h-[30px] min-w-[108px] items-center justify-between gap-3 px-2.5">{payload}</span>
                </Rail.Viewport>
              </Rail.Popup>
            </Rail.Positioner>
          </Rail.Portal>
        )}
      </Rail.Root>
      {searching && <JumpTo model={model} onDismiss={() => setSearching(false)} enabled={enabled} showShortcuts={showShortcuts} />}
      <ShortcutGuide search={openSearch} links={links} workspace={model.view !== 'settings'} open={help} show={showShortcuts}
        close={() => setHelp(false)} enabled={enabled} toggle={toggle} />
      <div role="navigation" className={tabBar ? 'fleet-nav fleet-tabbar' : 'fleet-nav'}
        aria-label={model.view === 'settings' ? 'Settings' : 'Workspace'}
        style={tabBar ? { '--tabs': pages.length, '--active-tab': pages.findIndex(page => page.active) } as CSSProperties : undefined}>
        {pages.map(link => <NavigationItem key={link.href} {...link} rail={handle} compact={compact} enabled={enabled}
          openList={model.view === 'settings' ? undefined : model.openList} />)}
      </div>
      {model.view !== 'settings' && <SessionReminder sessions={model.sessions} />}
      <SidebarResize compact={compact} preview={preview} commit={commit} />
    </aside>
  );
}

function AccountMenu({ model, enabled, showShortcuts, rail, compact, onOpenChange }: {
  model: FleetView | SettingsView; enabled: boolean; showShortcuts: () => void; rail: RailHandle; compact: boolean; onOpenChange: (open: boolean) => void;
}) {
  const accounts = model.view === 'settings' || model.accounts;
  const member = model.member?.trim() || 'Account';
  const workspace = model.view === 'settings' ? model.workspace : model.title;
  return <DropdownMenu modal={false} onOpenChange={onOpenChange}>
    <DropdownMenuTrigger render={<Rail.Trigger handle={rail} disabled={!compact} delay={0} closeDelay={90}
      payload={<bdi className="max-w-52 truncate">{member}</bdi>}
      render={<Button variant="ghost" className="fleet-account" aria-label={`Account menu for ${member}`} />} />}>
      <img className="fleet-brand size-5 shrink-0 rounded-[5px] object-contain" src={model.logo || '/fleet-icon.png'}
        width={20} height={20} alt="" />
      <bdi className="fleet-member truncate">{member}</bdi>
      <ChevronDown size={12} className="text-muted-foreground" aria-hidden />
    </DropdownMenuTrigger>
    <DropdownMenuContent align="start">
      <div className="fleet-account-info mb-1 flex items-center gap-2.5 border-b border-border px-2 py-2.5">
        {model.view !== 'settings' && accounts && model.memberId
          ? <MenuPicture key={model.memberId} name={member} member={model.memberId} />
          : <MemberPicture name={member} picture={model.view === 'settings' ? model.picture : null} />}
        <div className="min-w-0 wrap-anywhere">
          <bdi className="block text-[13px] font-medium">{member}</bdi>
          <div className="text-xs text-muted-foreground">{workspace && <><bdi>{workspace}</bdi> · </>}{roleName(model.role)}</div>
        </div>
      </div>
      {model.view !== 'settings' && model.accounts && <DropdownMenuItem onClick={() => location.assign('/account')}><Settings size={14} aria-hidden />Settings…</DropdownMenuItem>}
      <DropdownMenuItem onClick={showShortcuts} aria-keyshortcuts={enabled ? '?' : undefined}>
        <Keyboard size={14} aria-hidden />Keyboard shortcuts
        {enabled && <span className="ml-auto" aria-hidden><Keys keys={['?']} /></span>}
      </DropdownMenuItem>
      {model.leave && <DropdownMenuItem onClick={model.leave}><LogOut size={14} aria-hidden />{accounts ? 'Sign Out' : 'Leave Fleet'}</DropdownMenuItem>}
    </DropdownMenuContent>
  </DropdownMenu>;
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
    return <SearchField className={field === 'run-context' ? 'basis-64 md:max-w-xs' : 'ml-auto'}
      compact={field !== 'run-context'} shortcut={field !== 'run-context'}
      value={value} ariaLabel={label} placeholder={control.placeholder} onChange={update} />;
  }
  const options = Array.from(control.options, option => ({ value: option.value, label: option.value ? option.label : all || option.label, disabled: option.disabled }));
  if (field === 'run-status' || field === 'review-filter') {
    return <FilterTabs value={value} ariaLabel={label} options={options} onValueChange={update} />;
  }
  return <Choice value={value} ariaLabel={label} options={options} onValueChange={update} />;
}

const runFilters = [
  { field: 'run-source', label: 'Source', all: 'All sources' },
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
          <Popover.Popup className="fleet-filter-menu grid max-h-[var(--available-height)] w-80 max-w-[92vw] gap-0.5 overflow-y-auto rounded-xl border border-input bg-popover p-1 text-xs text-popover-foreground shadow-lg outline-none">
            <div className="flex items-center justify-between">
              <Popover.Title className="text-[13px] font-medium">Filter runs</Popover.Title>
              <Popover.Close render={<Button variant="ghost" size="icon-sm" aria-label="Close filters" />}><X size={14} aria-hidden /></Popover.Close>
            </div>
            {fields.map(item => <label key={item.field} className="items-center gap-2">
              {item.label}
              <Filter {...item} />
            </label>)}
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
  if (fleet.view === 'search') return createPortal(<WorkspaceSearch key={JSON.stringify([fleet.memberId, fleet.role, fleet.accounts])} fleet={fleet} />, document.querySelector('main')!);
  if (fleet.view === 'sessions') return createPortal(<Sessions fleet={fleet} />, document.getElementById('fleet-sessions')!);
  if (fleet.view === 'macs') return createPortal(<Overview key={fleet.memberId} fleet={fleet} />, document.getElementById('fleet-overview')!);
  if (fleet.view === 'resources') {
    return createPortal(<>
      <MacResources fleet={fleet} />
      <h2 className="text-[13px] font-medium">Usage history</h2>
      <div role="group" aria-label="Time range" className="fleet-tabs">
        {fleet.ranges.map(option => <Button key={option.value} size="sm" variant="tab" aria-pressed={option.value === fleet.range}
          disabled={option.disabled}
          onClick={() => fleet.setRange(option.value)}>{option.label}</Button>)}
      </div>
    </>, document.getElementById('resource-controls')!);
  }
  const runs = fleet.view === 'runs';
  const reload = document.getElementById(runs ? 'refresh-runs' : 'reload-library') as HTMLButtonElement;
  const refresh = createPortal(<Tooltip label={runs ? 'Refresh Runs' : 'Refresh Builds'}>
    <Button variant="outline" size="icon" className="fleet-refresh" aria-label="Refresh" onClick={() => reload.click()}>
      <RefreshCw size={15} aria-hidden />
    </Button>
  </Tooltip>, reload.parentElement!);
  const filters = createPortal(
    <div role="search" aria-label={runs ? 'Flow runs' : 'Builds'} className="fleet-list-tools flex flex-wrap items-center gap-2">
      {runs ? <>
        <Filter field="run-status" label="Run status" all="All runs" />
        <Filter field="flow-name" label="Find a flow" />
        {document.getElementById('run-context') && <Filter field="run-context" label="Find runs by branch, commit, app, author or ID" />}
        <RunFilters key={fleet.runs && 'run' in fleet.runs ? 'detail' : 'list'} />
      </> : <>
        <Filter field="review-filter" label="Review status" all="All builds" />
        <Filter field="release-search" label="Find a build" />
      </>}
    </div>, document.getElementById(runs ? 'run-controls' : 'build-controls')!,
  );
  if (!runs) {
    const waiting = document.getElementById('fleet-waiting');
    return <>
      {refresh}
      {filters}
      {waiting && fleet.waiting.length > 0 && createPortal(<div className="mb-4"><WaitingSessions fleet={fleet} /></div>, waiting)}
      <Builds library={fleet.library} />
      {fleet.picker && createPortal(<TestBuild key={fleet.picker.id} picker={fleet.picker} />, document.getElementById('builds')!)}
    </>;
  }
  return <>{refresh}{filters}{createPortal(<Runs results={fleet.runs} />, document.getElementById('run-results')!)}</>;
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

function SettingsHeading({ model }: { model: SettingsView }) {
  const root = document.getElementById('settings-heading');
  const page = model.tabs.find(tab => tab.active);
  return root && createPortal(<div className="fleet-page-header">
    <a href="/" className="inline-flex min-h-11 items-center gap-1 text-accent-text md:hidden">
      <ArrowLeft size={14} aria-hidden />Fleet
    </a>
    <span className="hidden text-secondary md:inline">{model.title}</span>
    {page && <><ChevronRight size={13} aria-hidden className="text-secondary" /><h1>{page.label}</h1></>}
  </div>, root);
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
    <DeviceGlyphLight className="sr-only" />
    <Sidebar model={model} enabled={enabled} toggle={toggle} />
    <HubBanner />
    {model.view === 'settings' && <SettingsHeading model={model} />}
    {model.view === 'settings' && model.profile && <Profile key={model.profile.id} settings={model.profile} />}
    {model.view === 'settings' && model.grace && <DisconnectGrace key={`${model.grace.seconds}:${model.grace.custom}`} policy={model.grace} />}
    {model.view === 'settings' && !!model.invitations?.length && <Invitations items={model.invitations} />}
    {model.view === 'settings' && model.addressReview && <EmailChanges key={model.addressReview.owner} review={model.addressReview} />}
    {model.view === 'settings' && !!model.members?.length && <Members members={model.members} />}
    {model.view === 'settings' && model.tokens && <Tokens key={`${model.tokens.owner}:${model.tokens.role}`} settings={model.tokens} />}
    {model.view === 'settings' && model.hub && createPortal(<HubAdministration key={model.hub} email={model.hubEmail} />, document.getElementById('hub')!)}
    {model.view === 'settings' && model.hooks && <Webhooks key={model.hooks.owner} admin={model.role === 'Admin'} request={model.hooks.request} />}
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
  if (document.body.classList.contains('account')) connectSettingsDashboard(draw, { profile: true, invitations: true, disconnectGrace: true, members: true, tokens: true, hooks: true, hub: true });
  else connectFleetDashboard(draw, { buildReview: true, buildPicker: true, search: true, pendingRunFilters: true });
  createRoot(shell).render(<DashboardApp />);
}
