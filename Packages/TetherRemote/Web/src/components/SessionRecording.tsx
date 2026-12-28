import { Loader2, Trash2 } from 'lucide-react';
import { DestructiveButton } from '../ui/MacControls.tsx';
import { useCallback, useLayoutEffect, useRef, useState } from 'react';
import type { Connection } from '../lib/connection.ts';
import type { InputController } from '../lib/input.ts';
import type { Mirror } from '../lib/mirror.ts';
import { saveBlob } from '../lib/saving.ts';
import { DEFAULT_RECORDING_BYTES, saveRecording, startSessionRecording, type SessionCapture } from '../lib/sessionRecording.ts';
import { mayShow } from '../lib/sessions.ts';
import { errorMessage, type Device } from '../types.ts';
import { pageSessions, useSessionCleanup } from './Sessions.tsx';

interface RecordingNotice {
  text: string;
  preparing?: boolean;
  error?: boolean;
  file?: File;
  unsaved?: boolean;
}

export function useSessionRecording(
  connection: Connection | null, device: Device | null, canvas: boolean, buildId: number | null,
) {
  const capture = useRef<SessionCapture | null>(null);
  const upload = useRef<AbortController | null>(null);
  const [startedAt, setStartedAt] = useState<number | null>(null);
  const [saving, setSaving] = useState(false);
  const [uploadRevision, setUploadRevision] = useState(0);
  const [notice, setNotice] = useState<RecordingNotice | null>(null);

  const discard = useCallback(() => {
    capture.current?.discard();
    capture.current = null;
    upload.current?.abort();
    upload.current = null;
    setStartedAt(null);
    setSaving(false);
    setNotice(null);
  }, []);

  useSessionCleanup(connection, device?.id, discard);
  useLayoutEffect(() => discard, [canvas, buildId, discard]);
  const stop = useCallback(() => capture.current?.stop(), []);

  function toggle(mirror: Mirror | null, input: InputController | null) {
    if (capture.current) return capture.current.stop();
    if (upload.current || !device || !connection?.isConnected || !mirror || !input) return;
    if (mirror.deviceId !== device.id || mirror.status !== 'live' || !mayShow(pageSessions.book.session(device.id))) return;
    const failed = (text: string) => {
      capture.current = null;
      setStartedAt(null);
      setSaving(false);
      setNotice({ text, error: true });
    };
    try {
      setNotice({ text: 'Preparing recording…', preparing: true });
      const maxBytes = connection.config?.fleetMaxRecordingBytes ?? DEFAULT_RECORDING_BYTES;
      capture.current = startSessionRecording({
        maxBytes,
        name: device.name,
        input,
        mirror,
        started() {
          setStartedAt(Date.now());
          setNotice(null);
        },
        cancelled: discard,
        frame() {
          if (mirror.deviceId !== device.id || !connection.isConnected || !mayShow(pageSessions.book.session(device.id))
            || mirror.status === 'ended' || mirror.status === 'idle') {
            throw new Error('Recording discarded because the session ended.');
          }
          return mirror.recordingFrame();
        },
        saving() {
          setStartedAt(null);
          setSaving(true);
          setNotice({ text: 'Saving recording… Keep this tab open.' });
        },
        finished(file, reachedLimit) {
          capture.current = null;
          const controller = new AbortController();
          upload.current = controller;
          const limit = maxBytes % 1048576 === 0 ? (maxBytes / 1048576) + ' MiB' : maxBytes.toLocaleString() + ' bytes';
          const reason = reachedLimit ? 'Recording stopped at ' + limit + '. ' : '';
          setNotice({ text: `${reason}Saving recording… Keep this tab open.`, file });
          void saveRecording(file, buildId, controller.signal).then((result) => {
            if (upload.current !== controller) return;
            upload.current = null;
            setSaving(false);
            if (result.uploaded) setUploadRevision(value => value + 1);
            setNotice({ ...result, text: reason + result.text, file });
          });
        },
        failed,
      });
    } catch (error) {
      failed(errorMessage(error));
    }
  }

  function download() {
    if (!notice?.file) return;
    try {
      saveBlob(notice.file, notice.file.name);
      if (notice.unsaved) setNotice({ text: 'Downloading the recording.', file: notice.file });
    } catch (error) {
      setNotice({ ...notice, error: true, text: `Couldn’t download the recording. ${errorMessage(error)}` });
    }
  }

  return { startedAt, saving, notice, uploadRevision, toggle, stop, discard, download, cancelUpload: () => upload.current?.abort() };
}

export function RecordingLayer({ recording }: { recording: ReturnType<typeof useSessionRecording> }) {
  const { notice, saving, discard, download, cancelUpload } = recording;
  if (!notice) return null;
  return (
    <div className="fixed top-14 left-1/2 z-50 flex flex-wrap w-max max-w-[min(90vw,560px)] -translate-x-1/2 items-center gap-2 rounded-lg border border-separator bg-elevated px-3 py-2 shadow-lg">
      {(saving || notice.preparing) && <Loader2 className="size-4 flex-none animate-spin" aria-hidden />}
      <p role={notice.error ? 'alert' : 'status'}
        className={`min-w-0 flex-[1_1_140px] break-words text-[12px] ${notice.error ? 'text-error' : 'text-primary'}`}>{notice.text}</p>
      {notice.file && <button type="button" className="push-button small flex-none" onClick={download}>Download</button>}
      {notice.file && saving && <button type="button" className="push-button small flex-none" onClick={cancelUpload}>Cancel Upload</button>}
      {!saving && (notice.unsaved ? (
        <DestructiveButton icon={Trash2} className="small flex-none" onClick={discard}>Discard Recording</DestructiveButton>
      ) : (
        <button type="button" className="push-button small flex-none" onClick={discard}>{notice.preparing ? 'Cancel' : 'Dismiss'}</button>
      ))}
    </div>
  );
}
