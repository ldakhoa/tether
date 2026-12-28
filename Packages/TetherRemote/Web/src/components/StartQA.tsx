import { MacCheckbox } from '../ui/MacControls.tsx';
import { useLayoutEffect, useRef, useState } from 'react';
import type { Device } from '../types.ts';
import type { Connection } from '../lib/connection.ts';
import { installApps } from '../lib/appUpload.ts';
import { downloadBuild, type FleetBuild } from '../lib/fleetBuild.ts';
import { hostAction, isQAReview, verifyDownload, type QAReview } from '../lib/fleetIntent.ts';
import { canClearApp } from '../lib/flowCapture.ts';
import { callToolMessage, parseJSON, replyText } from '../lib/tools.ts';
import { pageSessions } from './Sessions.tsx';

type Props = {
  connection: Connection; member: string; device: Device; build: FleetBuild;
  onHostName: (name: string) => void;
  session: string | null; ready: boolean; attach: () => void;
};
type Intent = { controller: AbortController; session: string | null; control: string | null };

export function StartQA(props: Props) {
  const { connection, device, member, build, session } = props;
  const current = useRef(props);
  const pending = useRef<Intent | null>(null);
  const [review, setReview] = useState<QAReview>();
  const [clean, setClean] = useState(false);
  const [message, setMessage] = useState('');
  const [launch, setLaunch] = useState<string>();
  const dialog = useRef<HTMLDialogElement>(null);
  const control = () => pageSessions.controlKey(device.id);
  const fields = { member, device: device.id, build: build.id };
  function cancel(reason = '') {
    pending.current?.controller.abort();
    pending.current = null;
    setReview(undefined);
    setLaunch(undefined);
    setClean(false);
    setMessage(reason);
  }
  function failed() {
    cancel('QA stopped. Check the device before starting again.');
  }
  useLayoutEffect(() => {
    current.current = props;
    const run = pending.current;
    if (run && ((run.session && session !== run.session) || (run.control && control() !== run.control)
      || (review && (session !== run.session || control() !== run.control)))) failed();
  });
  useLayoutEffect(() => {
    const off = connection.on('disconnected', failed);
    return () => { off(); pending.current?.controller.abort(); pending.current = null; };
  }, [connection]);
  useLayoutEffect(() => {
    if (review) dialog.current?.showModal();
  }, [review]);

  function valid(run: Intent) {
    run.controller.signal.throwIfAborted();
    if (!connection.isConnected || member !== connection.config?.fleetMember || pending.current !== run
      || (run.session && current.current.session !== run.session) || (run.control && control() !== run.control)) {
      throw new Error('Session changed');
    }
  }

  async function inspect() {
    if (pending.current) return;
    const run = { controller: new AbortController(), session, control: control() };
    pending.current = run;
    setMessage('Checking availability…');
    try {
      const info = await hostAction('qa', { ...fields, action: 'inspect', session },
        AbortSignal.any([run.controller.signal, AbortSignal.timeout(12_000)]));
      valid(run);
      if (!isQAReview(info, current.current.device)
        || current.current.session !== session || control() !== run.control) throw new Error();
      props.onHostName(info.hostName);
      setReview(info);
      setMessage('');
    } catch {
      if (pending.current === run) cancel('QA unavailable. Check access and device availability.');
    }
  }

  async function start(info: QAReview) {
    const run = pending.current;
    if (!run || !dialog.current?.open) return;
    dialog.current.close();
    setReview(undefined);
    setMessage('Confirming…');
    const signal = run.controller.signal;
    const timer = setTimeout(() => { if (pending.current === run) failed(); }, 300_000);
    try {
      valid(run);
      const permit = await hostAction('qa', { ...fields, session, action: 'confirm', revision: info.revision, clean }, signal);
      valid(run);
      if (!permit?.confirmation || typeof permit.confirmation !== 'string' || permit.boot !== info.boot
        || current.current.session !== session || control() !== run.control) throw new Error();
      setMessage('Connecting…');
      props.attach();
      // Opening the device only requests the hold. Wait for the host to grant it before boot.
      let boot = info.boot;
      for (;;) {
        valid(run);
        run.control ??= control();
        run.session ??= current.current.session;
        if (run.control && boot) {
          boot = false;
          setMessage('Starting device…');
          await connection.request(requestId => ({ type: 'boot', requestId, deviceId: device.id }));
          continue;
        }
        if (run.session && run.control && current.current.ready) break;
        await new Promise(resolve => setTimeout(resolve, 150));
      }
      const grant = { ...fields, session: run.session, confirmation: permit.confirmation };
      setMessage('Checking build…');
      const approved = await hostAction('qa', { ...grant, action: 'install' }, signal);
      valid(run);
      if (approved.clean !== clean || approved.bundleId !== (build.bundle_id ?? null)
        || !/^[a-f0-9]{64}$/.test(approved.sha256)) throw new Error();
      const target = current.current.device;
      const file = await downloadBuild(build, target, signal, n => setMessage('Downloading · ' + n + '%'));
      if (!file.size) throw new Error();
      await verifyDownload(file, approved.sha256);
      valid(run);
      if (!current.current.ready || await installApps(connection, target, [file], notice => {
        if (!signal.aborted && notice.running) setMessage(notice.text);
      }, signal) !== 1) throw new Error();
      valid(run);
      if (clean) {
        setMessage('Clearing app data…');
        const reset = await hostAction('qa', { ...grant, action: 'reset' }, signal);
        valid(run);
        if (!reset.bundleId || reset.bundleId !== build.bundle_id || !current.current.ready) throw new Error();
        const result = await connection.request(id => callToolMessage(id, device.id, 'flow_step',
          { mode: 'verify', step: { clear_state: reset.bundleId } }));
        valid(run);
        if (parseJSON(result, 'reset').status !== 'passed') throw new Error();
      }
      setMessage('Installed');
      setLaunch(approved.bundleId || undefined);
    } catch {
      if (pending.current === run) failed();
    } finally {
      clearTimeout(timer);
    }
  }

  async function openApp(bundle: string) {
    const run = pending.current;
    if (!run || !props.ready) return;
    setLaunch(undefined);
    setMessage('Launching…');
    try {
      valid(run);
      replyText(await connection.request(id => callToolMessage(id, device.id, 'launch_app', { bundle_id: bundle })), 'launch');
      valid(run);
      setMessage('Launched');
    } catch {
      if (pending.current === run) failed();
    }
  }
  return <>
    <span role="status">{message}</span>
    {!pending.current && <button type="button" className="push-button primary" onClick={inspect}>Start QA…</button>}
    {launch && <button type="button" className="push-button primary" disabled={!props.ready}
      onClick={() => openApp(launch)}>Launch</button>}
    {review && <dialog className="dialog w-[min(390px,calc(100vw-32px))]!" ref={dialog}
      aria-labelledby="qa-title" onCancel={() => cancel()}>
      <div className="flex flex-col gap-3 text-[13px] text-secondary wrap-anywhere">
        <h2 id="qa-title" className="font-semibold text-primary">Start QA on {review.deviceName}?</h2>
        <p>{review.boot && 'Start the device. '}{review.installed ? 'Reinstall' : 'Install'} {build.name} · Build {build.id} on {review.hostName}. Approve the installation on the Mac.</p>
        {review.canClean && build.bundle_id && canClearApp(build.bundle_id, { bundleId: build.bundle_id })
          && ['simulator', 'emulator'].includes(device.kind) && <label className="flex gap-2 items-start">
          <MacCheckbox checked={clean} onChange={event => setClean(event.target.checked)} />
          Clear all data for {build.bundle_id} after this install
        </label>}
        <div className="flex justify-end gap-2">
          <button type="button" className="push-button" onClick={() => cancel()}>Cancel</button>
          <button type="button" className="push-button primary" onClick={() => start(review)}>Start QA</button>
        </div>
      </div>
    </dialog>}
  </>;
}
