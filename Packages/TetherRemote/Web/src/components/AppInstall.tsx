// Installing an app file: dropped on a device, or chosen with Add Apps… in More Actions and the
// Apps tab. One hook serves the whole page, so an install keeps going, with its notice, while
// another device or view is shown.

import { useEffect, useRef, useState } from 'react';
import type { Connection } from '../lib/connection.ts';
import { appExtension, appFileProblem, appInstallRefusal, installApps } from '../lib/appUpload.ts';
import type { AppDevice, InstallNotice } from '../lib/appUpload.ts';

export function useAppInstall(connection: Connection | null, tools: ReadonlySet<string>) {
  const inputRef = useRef<HTMLInputElement>(null);
  const running = useRef<AbortController | null>(null);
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

  /** Installs dropped or chosen files on `device`, or says why they cannot be. */
  async function install(device: AppDevice | null, files: File[], folders: string[] = []) {
    // Another install is under way: its notice, with Cancel, is already up.
    if (running.current) return;
    if (!connection || !device) {
      setNotice({ text: 'Select a running device to install an app on it.', error: true });
      return;
    }
    const problem = refusal() ?? appFileProblem(files, folders, device);
    if (problem) {
      setNotice({ text: problem, error: true });
      return;
    }
    const controller = new AbortController();
    running.current = controller;
    const installed = await installApps(connection, device, files, (next) => {
      // A page that has moved to another host shows nothing about the last one.
      if (running.current === controller) setNotice(next);
    }, controller.signal);
    if (running.current === controller) running.current = null;
    if (installed) setRevision((value) => value + 1);
  }

  return {
    inputRef,
    notice,
    revision,
    install,
    /** Whether Add Apps… is offered at all. */
    available: refusal() === null,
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
