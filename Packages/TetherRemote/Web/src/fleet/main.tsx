import '../themeBoot.ts';
import './style.css';
import {
  Activity, ArrowLeft, Boxes, ChevronDown, CircleUserRound, KeyRound, ListChecks, LogOut,
  MonitorSmartphone, PanelLeft, PanelsTopLeft, Settings, SlidersHorizontal, UserRound, UsersRound, Webhook,
} from 'lucide-react';
import type { LucideIcon } from 'lucide-react';
import { useCallback, useEffect, useLayoutEffect, useState, useSyncExternalStore } from 'react';
import { createPortal } from 'react-dom';
import { createRoot } from 'react-dom/client';
import { LiveStore } from '../lib/liveStore.ts';
import { MacFilterField, MacSegmentedControl } from '../ui/MacControls.tsx';
import { MacMenu, MacMenuItem, MacMenuSeparator } from '../ui/MacMenu.tsx';
import { MacSelect } from '../ui/MacSelect.tsx';
import { MacTooltip, MacTooltipProvider } from '../ui/MacTooltip.tsx';
import { roleName } from './dashboard.ts';
import type { Dashboard, FleetView, SettingsView } from './dashboard.ts';
import { Overview, WaitingSessions } from './Overview.tsx';
import { TestBuild } from './TestBuild.tsx';
import { Runs } from './Runs.tsx';
import { Builds } from './Builds.tsx';
import { mountActivity } from './WatchActivity.tsx';

type Draw = (model: Dashboard) => void;
declare function connectFleetDashboard(draw: Draw, features: { buildReview: boolean; buildPicker: boolean }): void;
declare function connectSettingsDashboard(draw: Draw): void;

const current = new LiveStore<Dashboard>({ view: 'welcome', title: 'Tether fleet' });
const settingsIcons: Record<string, LucideIcon> = {
  '#profile': UserRound, '#team': UsersRound, '#defaults': SlidersHorizontal, '#tokens': KeyRound, '#hooks': Webhook,
};

function NavigationItem({ href, label, icon: Symbol, active, count }: {
  href: string; label: string; icon: LucideIcon; active?: boolean; count?: number;
}) {
  return (
    <a href={href} className="fleet-link" aria-current={active ? 'page' : undefined} title={label} aria-label={label}>
      <Symbol size={16} strokeWidth={1.85} aria-hidden /><span>{label}</span>
      {count !== undefined && <span className="ml-auto hidden text-xs tabular-nums opacity-70 md:block">{count}</span>}
    </a>
  );
}

function Sidebar({ model }: { model: FleetView | SettingsView }) {
  const [compact, setCompact] = useState(() => {
    try { return localStorage.getItem('tether.fleet.compact') === 'true'; } catch { return false; }
  });
  useEffect(() => {
    try { localStorage.setItem('tether.fleet.compact', String(compact)); } catch {}
  }, [compact]);
  useEffect(() => {
    const shortcut = (event: KeyboardEvent) => {
      if (event.defaultPrevented || event.isComposing || event.altKey || event.shiftKey || !(event.metaKey || event.ctrlKey)
        || event.key.toLowerCase() !== 'b' || !matchMedia('(min-width: 768px)').matches) return;
      event.preventDefault();
      if (!event.repeat) setCompact(current => !current);
    };
    addEventListener('keydown', shortcut);
    return () => removeEventListener('keydown', shortcut);
  }, []);
  const label = compact ? 'Expand Sidebar' : 'Collapse Sidebar';
  return (
    <div data-compact={compact} className="flex h-full min-w-0 flex-col gap-3 md:gap-6">
      <div className="flex min-w-0 items-center gap-2.5 px-1">
        <div className="fleet-emblem fleet-brand"><PanelsTopLeft size={18} strokeWidth={1.75} aria-hidden /></div>
        <div className="fleet-brand min-w-0 flex-1">
          <h1 className="truncate text-[15px] font-semibold" title={model.title}>{model.title}</h1>
          <div className="hidden text-[11px] text-secondary md:block">{model.view === 'settings' ? 'Tether fleet' : 'Workspace'}</div>
        </div>
        <div className="hidden md:block">
          <MacTooltip label={label} shortcut={navigator.platform.startsWith('Mac') ? '⌘B' : 'Ctrl+B'} side="right">
            <button type="button" className="fleet-icon" aria-label={label} aria-expanded={!compact}
              onClick={() => setCompact(current => !current)}><PanelLeft size={17} aria-hidden /></button>
          </MacTooltip>
        </div>
        {model.view !== 'settings' && <div className="md:hidden"><MacMenu trigger={
          <button type="button" aria-label="Account menu" className="fleet-icon"><CircleUserRound size={19} aria-hidden /></button>
        }>
          <div className="max-w-52 truncate px-2.5 py-1 text-xs text-secondary">{model.member}</div>
          <MacMenuSeparator />
          {model.accounts && <MacMenuItem label="Settings…" icon={<Settings size={14} />} onClick={() => location.assign('/account')} />}
          <MacMenuItem label={model.accounts ? 'Sign Out' : 'Leave Fleet'} icon={<LogOut size={14} />} onClick={model.leave} />
        </MacMenu></div>}
      </div>
      <div role="navigation" className="fleet-nav" aria-label={model.view === 'settings' ? 'Settings' : 'Workspace'}>
        {model.view === 'settings' ? <>
          <NavigationItem label="Fleet" href="/" icon={ArrowLeft} />
          {model.tabs.map(tab => <NavigationItem key={tab.href} {...tab} icon={settingsIcons[tab.href] ?? Settings} />)}
        </> : <>
          <NavigationItem label="Devices" href="#macs" icon={MonitorSmartphone} active={model.view === 'macs'} count={model.total} />
          {model.accounts && <NavigationItem label="Builds" href="/#builds" icon={Boxes} active={model.view === 'builds'} />}
          {model.accounts && <NavigationItem label="Runs" href="/#runs" icon={ListChecks} active={model.view === 'runs'} />}
          <NavigationItem label="Resources" href="#resources" icon={Activity} active={model.view === 'resources'} />
          {model.accounts && <NavigationItem label="Settings" href="/account" icon={Settings} />}
        </>}
      </div>
      <div className="mt-auto hidden min-w-0 border-t border-separator pt-3 md:block">
        {model.view === 'settings' ? <Identity model={model} /> : (
          <MacMenu side="top" align="start" trigger={
            <button type="button" aria-label={`Account menu for ${model.member}`} className="fleet-account">
              <Identity model={model} /><ChevronDown size={14} className="shrink-0 text-secondary" aria-hidden />
            </button>
          }>
            {model.accounts && <MacMenuItem label="Settings…" icon={<Settings size={14} />} onClick={() => location.assign('/account')} />}
            <MacMenuItem label={model.accounts ? 'Sign Out' : 'Leave Fleet'} icon={<LogOut size={14} />} onClick={model.leave} />
          </MacMenu>
        )}
      </div>
    </div>
  );
}

function Identity({ model }: { model: FleetView | SettingsView }) {
  return (
    <span className="flex min-w-0 flex-1 items-center gap-2.5 text-left">
      <span className="grid size-8 shrink-0 place-items-center rounded-full bg-pressed text-sm font-semibold" aria-hidden>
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
    return <MacFilterField className="basis-44" value={value} ariaLabel={label} placeholder={control.placeholder} onChange={update} />;
  }
  const options = Array.from(control.options, option => ({ value: option.value, label: option.value ? option.label : all || option.label }));
  return <MacSelect value={value} ariaLabel={label} options={options} onValueChange={update} />;
}

function Workspace({ fleet }: { fleet: FleetView }) {
  if (fleet.view === 'macs') return createPortal(<Overview fleet={fleet} />, document.getElementById('fleet-overview')!);
  if (fleet.view === 'resources') {
    return createPortal(<MacSegmentedControl ariaLabel="Time range" value={fleet.range} options={fleet.ranges}
      onChange={fleet.setRange} />, document.getElementById('resource-controls')!);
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

function DashboardApp() {
  const model = useSyncExternalStore(current.subscribe, current.getSnapshot);
  const entry = model.view === 'welcome' || model.view === 'access';
  useLayoutEffect(() => {
    document.body.dataset.dashboard = entry ? 'entry' : 'workspace';
    return () => { delete document.body.dataset.dashboard; };
  }, [entry]);
  if (entry) return <div className="flex flex-col items-center gap-3">
    <div className="fleet-emblem"><PanelsTopLeft size={18} aria-hidden /></div>
    <h1 className="text-center text-xl font-semibold">{model.title}</h1>
    {model.view === 'access' && <a href="/" className="text-xs text-accent-text">Back to Fleet</a>}
  </div>;
  return <MacTooltipProvider>
    <Sidebar model={model} />
    {model.view !== 'settings' && <Workspace key={model.memberId} fleet={model} />}
  </MacTooltipProvider>;
}

const shell = document.getElementById('fleet-shell');
const activity = document.getElementById('watch-activity');
if (activity) mountActivity(activity);
if (shell) {
  const draw: Draw = model => current.set(model);
  if (document.body.classList.contains('account')) connectSettingsDashboard(draw);
  else connectFleetDashboard(draw, { buildReview: true, buildPicker: true });
  createRoot(shell).render(<DashboardApp />);
}
