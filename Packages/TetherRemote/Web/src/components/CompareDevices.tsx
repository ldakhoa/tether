import { Columns2 } from 'lucide-react';
import { useEffect, useLayoutEffect, useRef, useState } from 'react';
import type { Device } from '../types.ts';
import { CANVAS_LIMIT } from '../lib/canvas.ts';
import type { Connection } from '../lib/connection.ts';
import { compare, pin, readChecks, sameTarget, virtual } from '../lib/comparison.ts';
import type { Attempt } from '../lib/comparison.ts';
import { DialogHeader, DialogError, useModal } from '../ui/MacDialog.tsx';
import { MacCheckbox } from '../ui/MacControls.tsx';
import { useSessions } from './Sessions.tsx';

type Props = {
  devices: Device[];
  members: readonly { id: string }[];
  link: Connection;
  booting: ReadonlySet<string>;
  add: (device: Device, start: boolean) => void;
  boot: (device: Device) => void;
  inspect: (id: string) => void;
};

export function CompareDevices(props: Props) {
  const { devices, members, link } = props;
  useSessions();
  const [open, show] = useState(false);
  const dialog = useModal(open);
  const [ids, choose] = useState(['', '']);
  const [source, edit] = useState('');
  const [attempts, record] = useState<Attempt[]>([]);
  const [reset, confirm] = useState('');
  const [busy, setBusy] = useState(false);
  const [error, report] = useState<string | null>(null);
  const job = useRef<AbortController | null>(null);
  const latest = useRef(devices);
  useLayoutEffect(() => { latest.current = devices; }, [devices]);
  useEffect(() => {
    const cancel = () => job.current?.abort();
    const off = link.on('disconnected', cancel);
    return () => { off(); cancel(); };
  }, [link]);

  const options = devices.filter(virtual);
  const pair = options.filter(d => ids.includes(d.id));
  const complete = pair.length === 2 && ids.every(id => devices.filter(d => d.id === id).length === 1);
  const included = (id: string) => members.some(m => m.id === id);
  const fits = members.length + pair.filter(d => !included(d.id)).length <= CANVAS_LIMIT;
  const controls = (id: string) => included(id) && link.isConnected && link.sessionAccess?.controlKey(id);
  const ready = complete && pair.every(d => controls(d.id) && d.state === 'booted');
  const stopped = pair.filter(d => d.state === 'shutdown');
  const locked = busy || attempts.length > 0;
  const allowed = complete && stopped.length > 0 && pair.every(d => controls(d.id)
    && !props.booting.has(d.id) && (d.state === 'booted' || (d.state === 'shutdown' && d.canBoot)));
  const different = attempts[0]?.results.findIndex((r, i) => r.status !== attempts[1]?.results[i]?.status) ?? -1;

  async function run(retry?: Attempt) {
    if (job.current || (!retry && !ready)) return;
    const controller = new AbortController();
    job.current = controller;
    report(null);
    setBusy(true);
    try {
      const checks = readChecks(source);
      if (retry && (!retry.retry || reset !== retry.target.id || !sameTarget(retry.target, link, devices))) {
        throw new Error();
      }
      const targets = retry ? [retry.target] : pair.map(d => pin(link, d));
      if (retry) {
        record(old => old.map(a => a === retry ? { ...a, retry: false } : a));
        confirm('');
      }
      const next = await compare(link, () => latest.current, checks, targets, controller.signal);
      record(old => [...old, ...next]);
    } catch {
      report('Could not validate the flow or keep control. Review the file and both devices before trying again.');
    } finally {
      job.current = null;
      setBusy(false);
    }
  }

  function close() { job.current?.abort(); show(false); confirm(''); }
  return <>
    <button type="button" className="capsule-button" title="Compare Devices" aria-label="Compare Devices"
      onClick={() => show(true)}><Columns2 size={16} aria-hidden /></button>
    <dialog className="dialog" ref={dialog} aria-labelledby="compare-title" onCancel={close}>
      <section className="flex flex-col gap-3 text-[12px] text-primary">
        <DialogHeader id="compare-title" title="Compare Devices"
          subtitle="Choose two simulators or emulators. Each device starts from its current screen." />
        {ids.map((id, i) => <label key={i} className="flex items-center gap-2">
          Device {i + 1}
          <select className="min-w-0 flex-1 rounded-md bg-control p-1" value={id} disabled={locked}
            onChange={e => choose(ids.map((value, index) => index === i ? e.target.value : value))}>
            <option value="">Choose a device…</option>
            {options.map(d => <option key={d.id} value={d.id} disabled={ids[1 - i] === d.id}>
              {d.name} · {d.id} · {props.booting.has(d.id) ? 'Starting' : d.state}
            </option>)}
          </select>
        </label>)}
        {complete && !pair.every(d => included(d.id)) ?
          <button className="push-button" disabled={!fits || locked} onClick={() => {
            if (complete && fits) pair.filter(d => !included(d.id)).forEach(d => props.add(d, false));
          }}>{fits ? 'Add Pair to Canvas' : 'Make room on the canvas'}</button> :
          complete && pair.some(d => !controls(d.id)) ?
            pair.filter(d => !controls(d.id)).map(d =>
              <button key={d.id} className="push-button" disabled={locked}
                onClick={() => props.add(d, false)}>Request Control of {d.name}</button>) :
          complete && !ready && <button className="push-button" disabled={!allowed || locked}
            onClick={() => { if (allowed) stopped.forEach(props.boot); }}>
            {allowed ? stopped.length === 2 ? 'Start Both' : 'Start ' + stopped[0].name : 'Waiting for control or startup…'}
          </button>}
        <label>YAML steps with tap, visible or absent by ID or label
          <textarea className="mt-1 block w-full rounded-lg bg-control p-2 font-mono" rows={6} spellCheck={false}
            placeholder={'steps:\n  - visible: {label: Reserve, exact: true}\n  - tap: {label: Reserve, exact: true}\n  - visible: {label: View trip, exact: true}'}
            disabled={locked} value={source} onChange={e => { edit(e.target.value); report(null); }} />
        </label>
        {different >= 0 && <strong>First difference at step {different + 1}</strong>}
        {attempts.map((attempt, i) => {
          const t = attempt.target;
          const current = sameTarget(t, link, devices) && included(t.id);
          return <div key={i} className="space-y-1 rounded-lg bg-control p-2">
            <div className="flex items-center justify-between gap-2">
              <strong>{t.name}{i >= 2 && ' · Rerun'}</strong>
              <button className="push-button" disabled={busy || !current} onClick={() => { close(); props.inspect(t.id); }}>Inspect</button>
            </div>
            {attempt.results.map((r, j) => <p key={j} className={r.status === 'failed' ? 'text-error' : ''}>
              {j + 1}. {r.status}{r.ms !== undefined && ' · ' + r.ms + ' ms'}
            </p>)}
            {attempt.retry && current && !busy && <>
              <label className="flex items-center gap-2">
                <MacCheckbox checked={reset === t.id} onChange={e => confirm(e.target.checked ? t.id : '')} />
                I reset this fixture
              </label>
              <button className="push-button" disabled={reset !== t.id} onClick={() => void run(attempt)}>Rerun from Step One</button>
            </>}
          </div>;
        })}
        <DialogError message={error} />
        <div className="dialog-actions">
          <button className="push-button" onClick={close}>{busy ? 'Stop' : 'Close'}</button>
          {attempts.length ? <button className="push-button" disabled={busy} onClick={() => {
            record([]); confirm(''); report(null);
          }}>New Comparison</button> :
            <button className="push-button primary" disabled={busy || !ready || !source.trim()} onClick={() => void run()}>
              {busy ? 'Comparing…' : 'Run on Both'}
            </button>}
        </div>
      </section>
    </dialog>
  </>;
}
