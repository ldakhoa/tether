import { Button } from './components/ui/button.tsx';
import { Choice, SearchField } from './Filters.tsx';
import { ArrowLeft } from 'lucide-react';
import { useId, useLayoutEffect, useRef, useState } from 'react';
import { Switch } from './components/ui/switch.tsx';
import { Device, MacCard } from './Overview.tsx';
import type { BuildPicker } from './dashboard.ts';

type Machines = Extract<BuildPicker, { hosts: unknown }>;

function BuildMac({ mac, select }: { mac: Machines['hosts'][number]; select: Machines['select'] }) {
  const note = useId();
  const availability = mac.compatible !== undefined ? `${mac.available} of ${mac.compatible} available` : undefined;
  return <MacCard mac={mac} noteId={note} availability={availability}>
    <Button variant="outline" size="sm" data-list-item="main" data-list-key={`mac:${mac.id}`}
      disabled={mac.blocked} focusableWhenDisabled className="aria-disabled:opacity-50"
      aria-describedby={mac.note ? note : undefined} aria-label={`Choose ${mac.name}`}
      onClick={() => { if (!mac.blocked) select(mac.id); }}>Choose</Button>
  </MacCard>;
}

export function TestBuild({ picker }: { picker: BuildPicker }) {
  const dialog = useRef<HTMLDialogElement>(null);
  const heading = useRef<HTMLHeadingElement>(null);
  const lastFocused = useRef<HTMLElement | null>(null);
  const [availableOnly, setAvailableOnly] = useState(false);
  const choosingMac = 'hosts' in picker;
  const groups = choosingMac ? [] : picker.groups.map(group => ({
    ...group, entries: availableOnly ? group.entries.filter(device => device.available) : group.entries,
  })).filter(group => group.entries.length);
  const count = groups.reduce((total, group) => total + group.entries.length, 0);
  useLayoutEffect(() => {
    const sheet = dialog.current!;
    sheet.showModal();
    return () => sheet.close();
  }, []);
  useLayoutEffect(() => { heading.current?.focus(); }, [choosingMac]);
  useLayoutEffect(() => {
    const previous = lastFocused.current;
    if (!previous || previous.isConnected && !previous.matches(':disabled')) return;
    lastFocused.current = null;
    if (document.activeElement !== document.body && document.activeElement !== dialog.current && document.activeElement !== previous) return;
    const replacement = Array.from(dialog.current!.querySelectorAll<HTMLElement>('[data-list-key]:not(:disabled)'))
      .find(item => item.dataset.listKey === previous.dataset.listKey);
    (replacement ?? dialog.current?.querySelector<HTMLInputElement>('input[type="search"]') ?? heading.current)?.focus();
  });

  return <dialog ref={dialog} aria-labelledby="test-build-title" aria-describedby="test-build-detail"
    onFocus={event => { if (event.target !== dialog.current) lastFocused.current = event.target; }}
    className="w-[min(600px,94vw)] border border-border p-0 text-foreground" onCancel={event => {
      event.preventDefault();
      picker.close();
    }}>
    <div className="flex max-h-[calc(100dvh-34px)] flex-col [@media(max-height:480px)]:max-h-none">
      <div className="shrink-0 border-b border-separator px-4 py-3">
        <div className="flex items-center justify-between gap-3">
          <h2 ref={heading} tabIndex={-1} id="test-build-title" className="outline-none">{choosingMac ? 'Choose a Mac' : 'Choose a Device'}</h2>
          <Button variant="outline" size="sm" onClick={picker.close}>Cancel</Button>
        </div>
        <p id="test-build-detail" className="mt-1 wrap-anywhere text-xs text-secondary">{picker.title}</p>
        {choosingMac && picker.browse && picker.hosts.length > 1 &&
          <Button variant="outline" size="sm" className="mt-3" onClick={picker.browse}>Browse devices on all Macs</Button>}
        {!choosingMac && <>
          <div className="mt-3 flex items-center gap-3">
            <button type="button" className="flex items-center gap-1 text-xs text-accent-text hover:underline" onClick={() => picker.select(null)}>
              <ArrowLeft size={13} aria-hidden />Macs
            </button>
            <span className="min-w-0 truncate font-medium">{picker.host}</span>
          </div>
          <div role="search" aria-label="Compatible devices" className="mt-2 flex flex-wrap items-center gap-2">
            <SearchField ariaLabel="Find a compatible device" placeholder="Device, model or Mac" value={picker.words}
              className="basis-44" onChange={words => picker.find(words, picker.version)} />
            <Choice ariaLabel="Device system" value={picker.version} className="max-w-52"
              options={[{ value: '', label: 'Any version' }, ...picker.versions]}
              onValueChange={version => picker.find(picker.words, version)} />
          </div>
          <div className="mt-2 flex items-center justify-between gap-2 text-xs text-secondary">
            <span role="status">{count} {count === 1 ? 'device' : 'devices'}</span>
            <label className="flex items-center gap-2">Available only
              <Switch checked={availableOnly} onCheckedChange={setAvailableOnly} aria-label="Available only" />
            </label>
          </div>
        </>}
      </div>
      <div className="thin-scroll flex min-h-32 flex-col gap-3 overflow-y-auto bg-muted p-4">
        {choosingMac ? <>
          {picker.hosts.map(mac => <BuildMac mac={mac} key={mac.id} select={picker.select} />)}
          {!picker.hosts.length && <p role="status" className="text-secondary">No connected Mac has a compatible device for this build.</p>}
        </> : <>
          {groups.map(group => <div key={group.key}>
            <h3 className="fleet-heading">{group.label}</h3>
            <div role="list" aria-label={group.label} className="fleet-card divide-y divide-separator">
              {group.entries.map(device => <Device key={device.key} device={device} canOpen={device.available} />)}
            </div>
          </div>)}
          {!groups.length && <p role="status" className="text-secondary">{!picker.host ? 'This Mac disconnected. Choose another Mac.'
            : availableOnly && picker.groups.length ? 'No matching devices are available. Turn off Available only to see why.'
            : picker.words || picker.version ? 'No devices match these filters.' : 'No compatible devices are available.'}</p>}
        </>}
      </div>
      <p className="shrink-0 border-t border-separator px-4 py-3 text-xs text-secondary">
        Review the build and device before starting QA. The Mac still asks for approval.
      </p>
    </div>
  </dialog>;
}
