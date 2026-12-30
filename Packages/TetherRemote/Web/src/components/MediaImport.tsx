// Photos and videos dropped on a device, or chosen with More Actions ▸ Import Media…, sent to its
// photo library. The single view's stage and the canvas's selected device both take them. An app
// file dropped there is handed on to be installed (see AppInstall.tsx).

import { useEffect, useLayoutEffect, useRef, useState } from 'react';
import type { DragEvent, Ref } from 'react';
import type { Connection } from '../lib/connection.ts';
import { classifyDrop, MAX_MEDIA_BYTES, MEDIA_ACCEPT, uploadMedia } from '../lib/mediaUpload.ts';
import { errorMessage } from '../types.ts';

interface Notice {
  text: string;
  error?: boolean;
  done?: boolean;
}

/**
 * Sends files to `deviceId`, with a notice that says how it goes. A drop that holds an app goes to
 * `installApps` instead, with the names of the folders dropped.
 */
export function useMediaImport(connection: Connection | null, deviceId: string | null,
  installApps: (files: File[], folders: string[]) => void) {
  const upload = useRef<(() => void) | null>(null);
  const [notice, setNotice] = useState<Notice | null>(null);
  const grant = deviceId && connection?.sessionAccess?.controlKey(deviceId);
  const current = () => !!deviceId && !!grant && connection?.sessionAccess?.controlKey(deviceId) === grant;

  // A finished import is news for a moment; a problem stays until it is dismissed.
  useEffect(() => {
    if (!notice?.done) return;
    const timer = setTimeout(() => setNotice(null), 6000);
    return () => clearTimeout(timer);
  }, [notice]);

  useLayoutEffect(() => {
    setNotice(null);
    return () => {
      upload.current?.();
      upload.current = null;
    };
  }, [connection, deviceId, grant]);

  /** Sends dropped or chosen files to the device, or says why they cannot be. */
  async function importMedia(files: File[], entries: (FileSystemEntry | null | undefined)[] = []) {
    const folders = entries.flatMap((entry) => (entry?.isDirectory ? [entry.name] : []));
    if ([...files.map((file) => file.name), ...folders].some((name) => classifyDrop(name).kind === 'app')) {
      setNotice(null);
      // A folder is in `files` too, as an entry of no use.
      installApps(files.filter((file) => !folders.includes(file.name)), folders);
      return;
    }
    if (upload.current) return;
    if (!connection || !deviceId || connection.protocolVersion < 5) {
      setNotice({ text: 'Open a live iPhone or iPad simulator or Android emulator mirror to import media.', error: true });
      return;
    }
    if (!grant || !connection.sessionAccess || !current()) return;
    const media = files.flatMap((file) => {
      const classification = classifyDrop(file.name);
      return classification.kind === 'media' ? [{ file, fileExtension: classification.fileExtension }] : [];
    });
    if (!media.length || media.length !== files.length || entries.some((entry) => entry?.isDirectory)) {
      setNotice({ text: 'Only image and video files can be imported, such as PNG, JPEG, MOV or MP4.', error: true });
      return;
    }
    if (files.some((file) => file.size === 0 || file.size > MAX_MEDIA_BYTES)) {
      setNotice({ text: 'Each file must be between 1 byte and 25 MiB.', error: true });
      return;
    }

    const controller = new AbortController();
    // The host may report a new session between chunks or files, before
    // the page redraws. Stop the whole batch on the first loss of control.
    const stop = connection.sessionAccess.followControl(deviceId, grant, () => controller.abort());
    upload.current = stop;
    let imported = 0;
    try {
      for (const { file, fileExtension } of media) {
        const label = `Uploading ${file.name} (${imported + 1} of ${media.length})`;
        setNotice({ text: `${label} · 0%` });
        await uploadMedia(connection, deviceId, file, fileExtension, (percent) => {
          setNotice({ text: `${label} · ${percent}%` });
        }, controller.signal);
        if (controller.signal.aborted) return;
        imported += 1;
      }
      setNotice({ text: `Imported ${imported} ${imported === 1 ? 'file' : 'files'}.`, done: true });
    } catch (error) {
      if (!controller.signal.aborted) {
        const prefix = imported ? `Imported ${imported} of ${media.length} files. ` : '';
        setNotice({ text: prefix + errorMessage(error), error: true });
      }
    } finally {
      stop();
      if (upload.current === stop) upload.current = null;
    }
  }

  return {
    grant, current,
    notice,
    dismiss: () => setNotice(null),
    importMedia,
    onDragOver(event: DragEvent<HTMLElement>) {
      if (event.dataTransfer.types.includes('Files')) {
        event.preventDefault();
        event.dataTransfer.dropEffect = 'copy';
      }
    },
    onDrop(event: DragEvent<HTMLElement>) {
      if (!event.dataTransfer.types.includes('Files')) return;
      event.preventDefault();
      const files = Array.from(event.dataTransfer.files);
      // Some browsers expose an app bundle only as a directory in the item list.
      void importMedia(files, Array.from(event.dataTransfer.items).map((item) => item.webkitGetAsEntry?.()));
    },
  };
}

export type MediaImport = ReturnType<typeof useMediaImport>;

/** The hidden file input More Actions ▸ Import Media… opens. */
export function MediaInput({ inputRef, media }: { inputRef: Ref<HTMLInputElement>; media: MediaImport }) {
  // The native chooser can return to the same input after the page has
  // changed device or the slot has acquired a new guest.
  const choosing = useRef(false);
  useLayoutEffect(() => { choosing.current = false; }, [media.grant]);
  return (
    <input
      ref={inputRef}
      id="media-input"
      type="file"
      className="visually-hidden"
      tabIndex={-1}
      aria-hidden="true"
      multiple
      accept={MEDIA_ACCEPT}
      onClick={event => {
        choosing.current = media.current();
        if (!choosing.current) event.preventDefault();
      }}
      onChange={(event) => {
        const chosenHere = choosing.current;
        choosing.current = false;
        const files = Array.from(event.target.files ?? []);
        event.target.value = '';
        if (files.length && chosenHere && media.current()) void media.importMedia(files);
      }}
    />
  );
}

/** How an import is going, or why it could not be done. */
export function MediaNotice({ media }: { media: MediaImport }) {
  const { notice } = media;
  if (!notice) return null;
  return (
    <div className="absolute bottom-3 left-1/2 z-30 flex max-w-[90%] -translate-x-1/2 items-center gap-2 rounded-lg border border-separator bg-elevated px-3 py-2 shadow-lg">
      <p className={`break-words text-[12px] ${notice.error ? 'text-error' : 'text-primary'}`}
        role={notice.error ? 'alert' : 'status'}>{notice.text}</p>
      <button type="button" className="push-button small" onClick={media.dismiss}>Dismiss</button>
    </div>
  );
}
