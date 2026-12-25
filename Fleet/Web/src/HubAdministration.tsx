import { HubCondition } from './HubCondition.tsx';
import { useLayoutEffect, useRef, useState, type ComponentProps, type KeyboardEvent } from 'react';
import { ScrollArea } from '@base-ui/react/scroll-area';
import { Button } from './components/ui/button.tsx';
import { Input } from './components/ui/input.tsx';
import { SignInLinks } from './SignInLinks.tsx';
import { FleetSystems } from './FleetSystems.tsx';
import { DevicePools } from './DevicePools.tsx';
import { AlertDestinations } from './AlertDestinations.tsx';
import { LaunchDefaults } from './LaunchDefaults.tsx';
import { ManageMacs } from './ManageMacs.tsx';
import { Choice, FilterTabs, SearchField } from './Filters.tsx';
import { ConfirmChange, HubPanel, useHubRead } from './HubPanel.tsx';
import { HubRefusal, message } from './hubRequest.ts';
import { ChevronRight, RefreshCw } from 'lucide-react';
import { settingGroups, settingName, settingValue } from './settingDisplay.ts';
import {
  applySettings, canChange, checkSettings, hubTabScroll, hubThumbTap, previewLimit, settingMatches, settingsRoute, startupLimit, webAdministration,
  type Draft, type HubSettings, type Setting,
} from './hubSettings.ts';

function HubPages(props: ComponentProps<typeof FilterTabs>) {
  const strip = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const bar = strip.current!;
    const reveal = () => {
      const tab = bar.querySelector('button[aria-pressed="true"]');
      if (tab && bar.scrollWidth > bar.clientWidth) {
        bar.scrollLeft += hubTabScroll(bar.getBoundingClientRect(), tab.getBoundingClientRect());
      }
    };
    reveal();
    const observer = new ResizeObserver(reveal);
    observer.observe(bar);
    return () => observer.disconnect();
  }, [props.value]);
  function navigate(event: KeyboardEvent<HTMLDivElement>) {
    if (event.metaKey || event.ctrlKey || event.altKey || event.shiftKey) return;
    const tabs = Array.from(event.currentTarget.querySelectorAll('button'));
    const index = tabs.indexOf(event.target as HTMLButtonElement);
    if (index < 0) return;
    const next = event.key === 'Home' ? 0 : event.key === 'End' ? tabs.length - 1
      : event.key === 'ArrowLeft' ? (index + tabs.length - 1) % tabs.length
      : event.key === 'ArrowRight' ? (index + 1) % tabs.length : null;
    if (next == null) return;
    event.preventDefault();
    tabs[next].focus({ preventScroll: true });
    tabs[next].click();
  }
  return <ScrollArea.Root className="hub-nav" overflowEdgeThreshold={1}>
    <ScrollArea.Viewport ref={strip} className="hub-pages" tabIndex={-1} onKeyDown={navigate}>
      <ScrollArea.Content>
        <FilterTabs {...props} />
      </ScrollArea.Content>
    </ScrollArea.Viewport>
    {/* WebKit can send a second, synthetic click to the tab above the track. */}
    <ScrollArea.Scrollbar orientation="horizontal" className="hub-scrollbar" onTouchEnd={event => event.preventDefault()}>
      <ScrollArea.Thumb className="hub-scroll-thumb" onPointerDownCapture={event => {
        const bar = strip.current;
        if (bar && event.pointerType === 'touch' && event.isPrimary) {
          bar.scrollLeft += hubThumbTap(event.clientX, event.currentTarget.getBoundingClientRect(), bar.clientWidth);
        }
      }} />
    </ScrollArea.Scrollbar>
  </ScrollArea.Root>;
}

function SettingValue({ row, value, update }: {
  row: Setting; value: string | null; update: (value: string | null | undefined) => void;
}) {
  const options = row.kind === 'choice' || row.kind === 'flag' ? row.choices : undefined;
  const label = 'New value for ' + settingName(row);
  const unit = row.kind === 'span' ? 'seconds' : row.kind === 'days' ? 'days' : row.kind === 'size' ? 'bytes'
    : row.key === 'recording-limit' ? 'MiB' : row.key === 'load-history' ? 'days' : '';
  return <div className="mt-2 grid gap-2">
    <div className="flex flex-wrap items-center gap-2">
      {value === null ? <span>Default · {row.default && settingValue(row, row.default)}</span>
        : options?.length ? <Choice ariaLabel={label} value={options.includes(value) ? value : null}
          options={options.map(word => ({ value: word, label: settingValue(row, word) }))} onValueChange={update} />
        : <Input aria-label={label} autoComplete="off" spellCheck={false} className="max-w-56" value={value}
          onChange={event => update(event.target.value)} placeholder={row.default} />}
      <Button variant="outline" onClick={() => update(value === null ? row.value : null)}>
        {value === null ? 'Set value' : 'Use default'}
      </Button>
    </div>
    {row.least != null && row.most != null && <p className="text-xs text-secondary">
      {row.least.toLocaleString()}–{row.most.toLocaleString()} {unit}
      {row.kind === 'span' && ' · e.g. 90s or 2h'}{row.kind === 'size' && ' · e.g. 20GB'}
      {row.kind === 'days' && ' · e.g. 7d'}
      {!!row.choices?.length && ' · or ' + row.choices.join(', ')}
    </p>}
  </div>;
}

function StartupLimit({ row }: { row: Setting }) {
  const [value, setValue] = useState('');
  const limit = startupLimit(row);
  if (!limit) return null;
  const result = previewLimit(row, value);
  return <div className="mt-3 grid min-w-0 gap-2">
    <p className="detail">{limit.hint} This preview stays in your browser.</p>
    <label className="grid gap-1">{limit.label} {limit.days ? '(days)' : '(bytes, MiB or GiB)'}
      <Input className="max-w-56" value={value} autoComplete="off" spellCheck={false}
        placeholder={limit.days ? '14' : '600 MiB'} inputMode={limit.days ? 'numeric' : 'text'}
        aria-invalid={!!result?.error} onChange={event => setValue(event.target.value)} />
    </label>
    <div role="status">
      {result?.error && <p className="text-error">{result.error}</p>}
      {result?.assignment && <p>Set this environment variable on the hub computer, then restart the hub.</p>}
    </div>
    {result?.assignment && <code className="select-all">{result.assignment}</code>}
  </div>;
}

const sources = { default: 'Hub default', file: 'Settings file', variable: 'Environment variable', option: 'Command-line option' };

function SettingRow({ row, change, value, error }: {
  row: Setting; change?: (value: string | null | undefined) => void; value?: string | null; error?: string;
}) {
  const [expanded, expand] = useState(false);
  const [preview, show] = useState(false);
  const name = settingName(row);
  const limit = startupLimit(row);
  const editing = value !== undefined;
  const source = sources[row.source];
  return <div className="py-3 wrap-anywhere @max-md:py-2">
    <div className="flex items-center gap-x-3 @max-md:grid @max-md:grid-cols-[minmax(0,1fr)_auto]">
      <div className="min-w-0 flex-1">
        <button type="button" className="flex min-h-7 items-center justify-self-start gap-1 rounded p-0 text-left text-[13px] hover:text-accent-text"
          aria-expanded={expanded} aria-label={'Details for ' + name} onClick={() => expand(!expanded)}>
          {name}
          <ChevronRight className={'shrink-0 text-secondary ' + (expanded ? 'rotate-90' : '')} size={13} aria-hidden />
        </button>
        {row.restart_needed && <p className="text-xs text-warning">Restart pending</p>}
        {row.editable === 'pinned' && <p className="detail">{source} overrides the settings file.</p>}
      </div>
      <span className="min-w-0 text-secondary tabular-nums @md:max-w-[45%] @md:text-right @max-md:col-start-1">{settingValue(row)}</span>
      {change && <Button variant="outline" size="sm" className="@max-md:col-start-2 @max-md:row-span-2 @max-md:row-start-1"
        aria-expanded={editing} aria-label={editing ? 'Discard change to ' + name : 'Edit ' + name}
        onClick={() => change(editing ? undefined : row.value)}>{editing ? 'Discard' : 'Edit'}</Button>}
      {limit && <Button variant="outline" size="sm" className="@max-md:col-start-2 @max-md:row-span-2 @max-md:row-start-1"
        aria-expanded={preview} aria-label={(preview ? 'Close preview for ' : 'Preview ') + name}
        onClick={() => show(!preview)}>{preview ? 'Close' : 'Preview'}</Button>}
    </div>
    {(expanded || editing) && <div className="mt-1 grid gap-1 text-xs text-secondary">
      {row.about && <p>{row.about}</p>}
      {expanded && <>
        <p><code>{row.key}</code> · {source}</p>
        {row.value && row.value !== settingValue(row) && <code className="select-all">{row.value}</code>}
        {row.default != null && row.default !== row.value && <p>Default · {row.default}</p>}
      </>}
      <p>{row.applies === 'live' ? 'Applies immediately' : 'Applies after restart'}
        {row.editable !== true && ' · Change on the hub computer'}</p>
    </div>}
    {row.refused && <p className="text-error">{row.refused}</p>}
    {limit && preview && <StartupLimit row={row} />}
    {editing && (change ? <SettingValue row={row} value={value} update={change} />
      : <p>Unsaved draft · {value ?? 'Use default'}</p>)}
    {error && <p className="text-error">{error}</p>}
  </div>;
}

function SettingsList({ data, reload }: { data: HubSettings; reload: () => void }) {
  const [words, search] = useState('');
  const [filter, setFilter] = useState('all');
  const [draft, edit] = useState<Draft>({});
  const [busy, pending] = useState(false);
  const [notice, say] = useState('');
  const [failure, fail] = useState<{ message: string; key?: string }>();
  const [plan, review] = useState<Awaited<ReturnType<typeof checkSettings>>>();
  const changed = Object.keys(draft);
  const rows = data.settings.filter(row => settingMatches(row, words) && (
    filter === 'all' || (filter === 'changes' && changed.includes(row.key)) ||
    (filter === 'editable' && canChange(data, row)) || (filter === 'restart' && row.restart_needed)
  ));
  function report(error: unknown) {
    const reply = error instanceof HubRefusal ? error.reply : undefined;
    fail({ message: message(error), key: reply?.key });
    if (reply?.code === 'changed_meanwhile' || reply?.code === 'web_administration_off') reload();
  }
  async function preview() {
    pending(true);
    say('');
    fail(undefined);
    try {
      const result = await checkSettings(data, draft);
      if (result.changes.length) review(result);
      else say('The settings file already has these values.');
    } catch (error) { report(error); }
    finally { pending(false); }
  }
  return <>
    {data.file_refused && <p className="text-error" role="alert">The settings file was refused. The values below are still in force. Correct the file on the hub computer. {data.fault}</p>}
    {!webAdministration(data) && <p role="status">Web administration is off. Make changes on the hub computer.</p>}
    <div className="flex flex-wrap items-center gap-2">
      <SearchField ariaLabel="Find settings" placeholder="Find a setting…" className="basis-52" shortcut={false} value={words} onChange={search} />
      <Choice ariaLabel="Show settings" className="@max-md:flex-auto" value={filter} onValueChange={setFilter} options={[
        { value: 'all', label: 'All settings' }, { value: 'editable', label: 'Editable here' },
        { value: 'restart', label: 'Pending restart' }, { value: 'changes', label: 'Drafts (' + changed.length + ')' },
      ]} />
      <Button variant="ghost" size="icon" aria-label="Refresh settings" title="Refresh settings" hub
        onClick={reload} disabled={busy}><RefreshCw size={14} aria-hidden /></Button>
    </div>
    {notice && <p role="status" className="my-2">{notice}</p>}
    {failure && <p role="alert" className="my-2 text-error wrap-anywhere">{failure.message}</p>}
    {!!changed.length && <div className="flex flex-wrap items-center gap-2 py-2">
      <span className="mr-auto text-secondary">{changed.length} in draft</span>
      <Button variant="outline" disabled={busy} onClick={() => { edit({}); setFilter('all'); fail(undefined); }}>Discard all</Button>
      {webAdministration(data) && <Button disabled={busy || data.file_refused} hub aria-haspopup="dialog" onClick={preview}>
        {busy ? 'Checking…' : 'Review changes'}
      </Button>}
    </div>}
    {!rows.length && <p className="fleet-empty">{data.settings.length ? 'No matching settings.' : 'No settings available.'}</p>}
    <div inert={busy} className="@container">
      {settingGroups(rows).map(({ name, items }) => <div key={name} className="mt-6">
        <h2>{name}</h2>
        <div className="divide-y divide-separator">
          {items.map(row => <SettingRow key={row.key} row={row} value={Object.hasOwn(draft, row.key) ? draft[row.key] : undefined}
            error={row.key === failure?.key ? failure.message : undefined}
            change={canChange(data, row) ? value => {
              const next = { ...draft };
              if (value === undefined) delete next[row.key];
              else next[row.key] = value;
              edit(next);
              fail(undefined);
              say('');
            } : undefined} />)}
        </div>
      </div>)}
    </div>
    {!!data.at_the_hub.length && <details className="border-t border-separator py-3">
      <summary className="cursor-pointer font-medium">On the hub computer</summary>
      {data.at_the_hub.map(item => <div key={item.ability} className="mt-4 grid gap-1 text-xs wrap-anywhere">
        <strong>{item.ability}</strong>
        <code>{item.command}</code>
        <p className="text-secondary">{item.why}</p>
      </div>)}
    </details>}
    {plan && <ConfirmChange title="Apply these changes?" action="Save settings" destructive={false}
      close={() => review(undefined)} disabled={data.version !== plan.version || !webAdministration(data)}
      confirm={async () => {
        try {
          await applySettings(plan);
          edit({});
          setFilter('all');
          say('Settings saved.');
          reload();
        } catch (error) { report(error); throw error; }
      }}>
      {data.version !== plan.version && <p role="alert">Settings changed. Check the new values and review your draft again.</p>}
      {plan.changes.map(({ key, to }) => {
        const row = data.settings.find(row => row.key === key)!;
        return <div key={key}>
          <strong>{settingName(row)}</strong>
          <p>{settingValue(row)} → {to === null ? 'Default (' + row.default + ')' : settingValue(row, to)}</p>
          <code className="text-xs text-secondary">{key}{to !== null && to !== settingValue(row, to) && ' = ' + to}</code>
          {['admin-tokens', 'cli-logins', 'web-administration'].includes(key) && (to ?? row.default)?.toLowerCase() === 'off' &&
            <p className="text-warning">Turning this back on requires the hub computer.
              {key === 'admin-tokens' && ' Existing administrator tokens stop working immediately.'}</p>}
          {key === 'component-installs' && <p>System downloads use disk space and may delay bookings.</p>}
        </div>;
      })}
      {plan.retention && <>
        <p>Macs that stay offline past this limit leave the fleet and need a new token to rejoin.
          Empty worker slots count as offline Macs. A pause, booking or unresolved hold can keep a Mac on the list.</p>
        {plan.retention.length ? <ul className="grid gap-1 text-xs wrap-anywhere">
          {plan.retention.map(({ name, impact }) => <li key={name}><strong>{name}</strong> · {impact}</li>)}
        </ul> : <p>No Macs are offline.</p>}
      </>}
      <p>These changes apply across the fleet. Higher limits can increase resource use and wait times.</p>
    </ConfirmChange>}
  </>;
}

export function HubAdministration({ email }: { email?: string }) {
  const read = useHubRead<HubSettings>(settingsRoute, 0);
  const [page, open] = useState('settings');
  return <section aria-label="Hub administration">
    <HubPages ariaLabel="Hub pages" options={[
      { value: 'settings', label: 'General' }, { value: 'status', label: 'Status' },
      { value: 'macs', label: 'Macs & links' }, { value: 'pools', label: 'Pools' },
      { value: 'systems', label: 'Systems' }, { value: 'defaults', label: 'App launches' },
      { value: 'alerts', label: 'Alerts' }, { value: 'company', label: 'Sign-in links' },
    ]} value={page} onValueChange={open} />
    {page === 'status' && <HubCondition />}
    <div hidden={page === 'status'}>
    <HubPanel label="hub settings" read={read}>{data => <>
      <div hidden={page !== 'settings'}>
        <SettingsList data={data} reload={read.reload} />
      </div>
      {page !== 'settings' && !webAdministration(data) && <p role="status">Web administration is off. Make changes on the hub computer.</p>}
      {page === 'macs' && <ManageMacs allowed={webAdministration(data)} />}
      {page === 'alerts' && <AlertDestinations allowed={webAdministration(data)} />}
      {page === 'company' && <SignInLinks allowed={webAdministration(data)} email={email} />}
      {page === 'systems' && <FleetSystems />}
      {page === 'pools' && <DevicePools allowed={webAdministration(data)} />}
      {page === 'defaults' && <LaunchDefaults allowed={webAdministration(data)} />}
    </>}</HubPanel>
    </div>
  </section>;
}
