import { ArrowLeft } from 'lucide-react';
import { useLayoutEffect, useRef } from 'react';
import { MacFilterField } from '../ui/MacControls.tsx';
import { MacSelect } from '../ui/MacSelect.tsx';
import { Device, MacCard } from './Overview.tsx';
import type { BuildPicker } from './dashboard.ts';

export function TestBuild({ picker }: { picker: BuildPicker }) {
  const dialog = useRef<HTMLDialogElement>(null);
  const heading = useRef<HTMLHeadingElement>(null);
  const choosingMac = 'hosts' in picker;
  useLayoutEffect(() => {
    const sheet = dialog.current!;
    sheet.showModal();
    return () => sheet.close();
  }, []);
  useLayoutEffect(() => { heading.current?.focus(); }, [choosingMac]);

  return <dialog ref={dialog} aria-labelledby="test-build-title" aria-describedby="test-build-detail"
    className="w-[min(600px,94vw)] border border-card-border p-0 text-primary" onCancel={event => {
      event.preventDefault();
      picker.close();
    }}>
    <div className="flex max-h-[calc(100dvh-34px)] flex-col">
      <div className="shrink-0 border-b border-separator px-4 py-3">
        <div className="flex items-center justify-between gap-3">
          <h2 ref={heading} tabIndex={-1} id="test-build-title" className="outline-none">{choosingMac ? 'Choose a Mac' : 'Choose a Device'}</h2>
          <button type="button" className="push-button small" onClick={picker.close}>Cancel</button>
        </div>
        <p id="test-build-detail" className="mt-1 wrap-anywhere text-xs text-secondary">{picker.title}</p>
        {!choosingMac && <>
          <div className="mt-3 flex items-center gap-3">
            <button type="button" className="flex items-center gap-1 text-xs text-accent-text hover:underline" onClick={() => picker.select(null)}>
              <ArrowLeft size={13} aria-hidden />Macs
            </button>
            <span className="min-w-0 truncate font-medium">{picker.host}</span>
          </div>
          <div role="search" aria-label="Compatible devices" className="mt-2 flex flex-wrap items-center gap-2">
            <MacFilterField ariaLabel="Find a compatible device" placeholder="Device name or model" value={picker.words}
              className="basis-44" onChange={words => picker.find(words, picker.version)} />
            <MacSelect ariaLabel="Device system" container={dialog} value={picker.version} className="max-w-52"
              options={[{ value: '', label: 'Any version' }, ...picker.versions]}
              onValueChange={version => picker.find(picker.words, version)} />
          </div>
        </>}
      </div>
      <div className="thin-scroll flex min-h-0 flex-col gap-3 overflow-y-auto overscroll-contain bg-window p-4">
        {choosingMac ? <>
          {picker.hosts.map(mac => <MacCard mac={mac} key={mac.id}>
            <button type="button" className="push-button small" disabled={mac.blocked} onClick={() => picker.select(mac.id)}
              title={mac.blocked ? mac.note : undefined} aria-label={`Choose ${mac.name}`}>Choose</button>
          </MacCard>)}
          {!picker.hosts.length && <p role="status" className="text-secondary">No connected Mac has a compatible device for this build.</p>}
        </> : <>
          {picker.groups.map(group => <div key={group.key}>
            <h3 className="fleet-heading">{group.label}</h3>
            <div role="list" aria-label={group.label} className="fleet-card divide-y divide-separator">
              {group.entries.map(device => <Device key={device.key} device={device} canOpen={device.available} />)}
            </div>
          </div>)}
          {!picker.groups.length && <p role="status" className="text-secondary">{!picker.host ? 'This Mac disconnected. Choose another Mac.'
            : picker.words || picker.version ? 'No devices match these filters.' : 'No compatible devices are available on this Mac.'}</p>}
        </>}
      </div>
      <p className="shrink-0 border-t border-separator px-4 py-3 text-xs text-secondary">
        Confirm installation on the device page. The Mac still asks for approval.
      </p>
    </div>
  </dialog>;
}
