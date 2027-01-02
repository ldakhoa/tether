import { Columns2 } from 'lucide-react';
import { useEffect, useLayoutEffect, useRef, useState, useSyncExternalStore } from 'react';
import type { Device } from '../types.ts';
import { CANVAS_LIMIT } from '../lib/canvas.ts';
import type { Connection } from '../lib/connection.ts';
import { currentTarget, sameTarget, virtual } from '../lib/comparison.ts';
import type { Attempt, Target } from '../lib/comparison.ts';
import { matchesChoice, type Comparison } from '../lib/comparisonState.ts';
import { DialogHeader, DialogError, useModal } from '../ui/MacDialog.tsx';
import { MacCheckbox } from '../ui/MacControls.tsx';
import { useSessions } from './Sessions.tsx';

type Props = {
  comparison: Comparison;
  devices: Device[];
  members: readonly { id: string }[];
  link: Connection;
  booting: ReadonlySet<string>;
  add: (device: Device, start: boolean) => void;
  boot: (device: Device, registration: string) => void;
  inspect: (id: string) => void;
};

export function CompareDevices(props: Props) {
  const { devices, members, link, comparison } = props;
  useSessions();
  const { open, choices, source, attempts, busy, error } = useSyncExternalStore(comparison.subscribe, comparison.getSnapshot);
  const dialog = useModal(open);
  const [reset, confirm] = useState<Target | null>(null);
  const ids = choices.map(choice => choice.id);
  const included = (id: string) => members.some(m => m.id === id);
  const selected = devices.filter(d => included(d.id));
  const latest = useRef(selected);
  useLayoutEffect(() => { latest.current = selected; });
  useLayoutEffect(() => {
    const off = link.on('disconnected', () => { comparison.stop(); confirm(null); });
    return () => { off(); comparison.stop(); };
  }, [link, comparison]);
  useEffect(() => {
    if (reset && !sameTarget(reset, link, selected)) confirm(null);
  }, [reset, link, selected]);

  const options = devices.filter(virtual);
  const pair = comparison.pair(link, devices) ?? [];
  const complete = pair.length === 2;
  const unregistered = choices.some(c => c.id && !c.registrationId?.trim());
  const changed = choices.map(c => !!c.id && !options.some(d => matchesChoice(c, d)));
  const replaced = changed.some(Boolean) && !unregistered;
  const fits = members.length + pair.filter(d => !included(d.id)).length <= CANVAS_LIMIT;
  const controls = (id: string) => included(id) && link.isConnected && link.sessionAccess?.controlKey(id);
  const ready = complete && pair.every(d => controls(d.id) && d.state === 'booted');
  const stopped = pair.filter(d => d.state === 'shutdown');
  const locked = busy || attempts.length > 0;
  const allowed = complete && stopped.length > 0 && pair.every(d => controls(d.id)
    && !props.booting.has(d.id) && (d.state === 'booted' || (d.state === 'shutdown' && d.canBoot)));
  const different = attempts[0]?.results.findIndex((r, i) => r.status !== attempts[1]?.results[i]?.status) ?? -1;

  function run(retry?: Attempt) {
    if ((!retry && !ready) || busy) return;
    void comparison.run(link, () => latest.current, retry, reset);
    confirm(null);
  }

  function close() { comparison.show(false); confirm(null); }
  return <>
    <button type="button" className="capsule-button" title="Compare Devices" aria-label="Compare Devices"
      onClick={() => comparison.show(true)}><Columns2 size={16} aria-hidden /></button>
    <dialog className="dialog" ref={dialog} aria-labelledby="compare-title" onCancel={close}>
      <section className="flex flex-col gap-3 text-[12px] text-primary">
        <DialogHeader id="compare-title" title="Compare Devices"
          subtitle="Choose two simulators or emulators. Each device starts from its current screen." />
        {ids.map((id, i) => <label key={i} className="flex items-center gap-2">
          Device {i + 1}
          <select className="min-w-0 flex-1 rounded-md bg-control p-1" value={changed[i] ? '' : id} disabled={locked}
            onChange={e => comparison.choose(i, options.find(d => d.id === e.target.value))}>
            <option value="">Choose a device…</option>
            {options.map(d => <option key={d.id} value={d.id} disabled={ids[1 - i] === d.id}>
              {d.name} · {d.id} · {props.booting.has(d.id) ? 'Starting' : d.state}
            </option>)}
          </select>
        </label>)}
        {replaced && <p role="status">{locked ? 'A device changed. Its original result is read-only.' : 'A device changed. Choose the pair again.'}</p>}
        {unregistered && !replaced && <p role="status">Choose the device again once the host can verify it. If needed, start it on the canvas or update the host.</p>}
        {complete && !pair.every(d => included(d.id)) ?
          <button className="push-button" disabled={!fits || busy || replaced} onClick={() => {
            if (fits) comparison.pair(link, devices)?.filter(d => !included(d.id)).forEach(d => props.add(d, false));
          }}>{fits ? 'Add Pair to Canvas' : 'Make room on the canvas'}</button> :
          complete && pair.some(d => !controls(d.id)) ?
            pair.filter(d => !controls(d.id)).map(d =>
              <button key={d.id} className="push-button" disabled={busy || replaced}
                onClick={() => { if (comparison.pair(link, devices)) props.add(d, false); }}>Request Control of {d.name} · {d.id}</button>) :
          complete && !ready && !locked && !replaced && !unregistered && <button className="push-button" disabled={!allowed || locked}
            onClick={() => { if (allowed) comparison.start(link, latest.current, props.booting, props.boot); }}>
            {allowed ? stopped.length === 2 ? 'Start Both' : 'Start ' + stopped[0].name + ' · ' + stopped[0].id : 'Waiting for control or startup…'}
          </button>}
        <label>YAML steps with tap, visible or absent by ID or label
          <textarea className="mt-1 block w-full rounded-lg bg-control p-2 font-mono" rows={6} spellCheck={false}
            placeholder={'steps:\n  - visible: {label: Reserve, exact: true}\n  - tap: {label: Reserve, exact: true}\n  - visible: {label: View trip, exact: true}'}
            disabled={locked} value={source} onChange={e => comparison.edit(e.target.value)} />
        </label>
        {different >= 0 && <strong>First difference at step {different + 1}</strong>}
        {attempts.map((attempt, i) => {
          const t = attempt.target;
          const current = currentTarget(t, link, selected);
          const checked = !!current && reset?.id === t.id && reset.grant === current.grant;
          return <div key={i} role="group" aria-label={t.name + ' · ' + t.id} className="space-y-1 rounded-lg bg-control p-2">
            <div className="flex items-center justify-between gap-2">
              <strong>{t.name}{i >= 2 && ' · Rerun'}</strong>
              <button className="push-button" disabled={busy || !current} onClick={() => { close(); props.inspect(t.id); }}>Inspect</button>
            </div>
            <div className="break-all font-mono text-[11px]">{t.id}</div>
            {attempt.results.map((r, j) => <p key={j} className={r.status === 'failed' ? 'text-error' : ''}>
              {j + 1}. {r.status}{r.ms !== undefined && ' · ' + r.ms + ' ms'}
            </p>)}
            {attempt.retry && current && !busy && <>
              <label className="flex items-center gap-2">
                <MacCheckbox checked={checked} onChange={e => confirm(e.target.checked ? current : null)} />
                I reset this fixture
              </label>
              <button className="push-button" disabled={!checked} onClick={() => void run(attempt)}>Rerun from Step One</button>
            </>}
          </div>;
        })}
        <DialogError message={error} />
        <div className="dialog-actions">
          <button className="push-button" onClick={close}>{busy ? 'Stop' : 'Close'}</button>
          {attempts.length ? <button className="push-button" disabled={busy} onClick={() => {
            comparison.clear(); confirm(null);
          }}>New Comparison</button> :
            <button className="push-button primary" disabled={busy || !ready || !source.trim()} onClick={() => void run()}>
              {busy ? 'Comparing…' : 'Run on Both'}
            </button>}
        </div>
      </section>
    </dialog>
  </>;
}
