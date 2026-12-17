// Installing an app file: dropped on a device, or chosen with Add Apps… in More Actions and the
// Apps tab. One hook serves the whole page, so an install keeps going, with its notice, while
// another device or view is shown.

import { useCallback, useEffect, useRef, useState } from 'react';
import type { Connection } from '../lib/connection.ts';
import { appExtension, appFileProblem, appInstallRefusal, installApps } from '../lib/appUpload.ts';
import type { AppDevice, InstallNotice } from '../lib/appUpload.ts';
import { downloadBuild, type FleetBuild } from '../lib/fleetBuild.ts';
import { errorMessage, type Device } from '../types.ts';
import { useSessionCleanup } from './Sessions.tsx';

export function useAppInstall(
  connection: Connection | null, tools: ReadonlySet<string>, fleetTarget: Device | null,
) {
  const inputRef = useRef<HTMLInputElement>(null);
  const running = useRef<AbortController | null>(null);
  const fleetInstall = useRef<AbortController | null>(null);
  /** The device Add Apps… was chosen for, kept while the file chooser is open. */
  const chosenFor = useRef<AppDevice | null>(null);
  const [notice, setNotice] = useState<InstallNotice | null>(null);
  /** Goes up after each install, for the list of apps to be read again. */
  const [revision, setRevision] = useState(0);

  useEffect(() => {
    if (!notice?.done) return;
    const timer = setTimeout(() => setNotice(null), 6000);
    return () => clearTimeout(timer);
  }, [notice]);

  useEffect(() => () => {
    running.current?.abort();
    running.current = null;
    setNotice(null);
  }, [connection]);

  const refusal = () => appInstallRefusal(connection?.protocolVersion ?? 0, tools);
  const available = refusal() === null;
  const cancelFleet = useCallback(() => fleetInstall.current?.abort(), []);
  useSessionCleanup(connection, available ? fleetTarget?.id : undefined, cancelFleet);

  /** Installs dropped or chosen files on `device`, or says why they cannot be. */
  async function install(device: AppDevice | null, source: File[] | FleetBuild, folders: string[] = []) {
    // Another install is under way: its notice, with Cancel, is already up.
    if (running.current) return;
    if (!connection || !device) {
      setNotice({ text: 'Select a running device to install an app on it.', error: true });
      return;
    }
    const reason = refusal();
    if (reason) {
      setNotice({ text: reason, error: true });
      return;
    }
    const controller = new AbortController();
    running.current = controller;
    const report = (next: InstallNotice) => {
      // A page that has moved to another host shows nothing about the last one.
      if (running.current === controller) setNotice(next);
    };
    try {
      let files: File[];
      if (Array.isArray(source)) {
        files = source;
      } else {
        if (!connection.isConnected || !fleetTarget || fleetTarget.id !== device.id) {
          throw new Error('Select the device you opened this build for.');
        }
        fleetInstall.current = controller;
        const text = `Downloading ${source.name}`;
        report({ text: `${text}…`, running: true });
        files = [await downloadBuild(source, fleetTarget, controller.signal, (percent) => {
          report({ text: `${text} · ${percent}%`, running: true });
        })];
        controller.signal.throwIfAborted();
      }
      const problem = appFileProblem(files, folders, device);
      if (problem) throw new Error(problem);
      const installed = await installApps(connection, device, files, report, controller.signal);
      if (installed && running.current === controller) setRevision((value) => value + 1);
    } catch (error) {
      report(controller.signal.aborted ? { text: 'Install cancelled.', done: true }
        : { text: errorMessage(error), error: true });
    } finally {
      if (running.current === controller) running.current = null;
      if (fleetInstall.current === controller) fleetInstall.current = null;
    }
  }

  return {
    inputRef,
    notice,
    revision,
    install,
    /** Whether Add Apps… is offered at all. */
    available,
    busy: Boolean(notice?.running),
    choose(device: AppDevice) {
      const input = inputRef.current;
      if (!input || running.current) return;
      chosenFor.current = device;
      input.accept = `.${appExtension(device)}`;
      input.click();
    },
    chosen(files: File[]) {
      void install(chosenFor.current, files);
    },
    cancel: () => running.current?.abort(),
    cancelFleet,
    dismiss: () => setNotice(null),
  };
}

export type AppInstall = ReturnType<typeof useAppInstall>;

/** The hidden file input Add Apps… opens, and how an install is going. */
export function AppInstallLayer({ apps }: { apps: AppInstall }) {
  const { notice } = apps;
  return (
    <>
      <input
        ref={apps.inputRef}
        id="app-input"
        type="file"
        className="visually-hidden"
        tabIndex={-1}
        aria-hidden="true"
        multiple
        onChange={(event) => {
          const files = Array.from(event.target.files ?? []);
          event.target.value = '';
          if (files.length) apps.chosen(files);
        }}
      />
      {notice && (
        <div id="app-install-notice"
          className="fixed bottom-[72px] left-1/2 z-50 flex w-max max-w-[min(90vw,560px)] -translate-x-1/2 items-center gap-2 rounded-lg border border-separator bg-elevated px-3 py-2 shadow-lg">
          <p className={`min-w-0 break-words text-[12px] ${notice.error ? 'text-error' : 'text-primary'}`}
            role={notice.error ? 'alert' : 'status'}>{notice.text}</p>
          <button type="button" className="push-button small flex-none"
            onClick={notice.running ? apps.cancel : apps.dismiss}>{notice.running ? 'Cancel' : 'Dismiss'}</button>
        </div>
      )}
    </>
  );
}
