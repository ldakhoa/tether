// The Settings tab's Snapshots section for a running Android emulator: the snapshots it has, and
// saving its state as a new one, through list_emulator_snapshots and save_emulator_snapshot.
// Loading and deleting a snapshot erase data, so the page leaves them to Tether on the Mac.

import { useCallback, useEffect, useRef, useState } from 'react';
import {
  MAX_SNAPSHOT_NAME,
  parseSnapshots,
  saveArgs,
  snapshotDetail,
  suggestedSnapshotName,
} from '../lib/emulatorSnapshots.ts';
import type { EmulatorSnapshot } from '../lib/emulatorSnapshots.ts';
import { replyText } from '../lib/tools.ts';
import { errorMessage } from '../types.ts';
import type { CallTool } from '../types.ts';

export function EmulatorSnapshots({ deviceId, callTool, canSave }: {
  deviceId: string;
  callTool: CallTool;
  canSave: boolean;
}) {
  const [snapshots, setSnapshots] = useState<EmulatorSnapshot[] | null>(null);
  const [name, setName] = useState('');
  const [busy, setBusy] = useState(false);
  const [status, setStatus] = useState('');
  const [error, setError] = useState('');

  // The parent may pass a new callTool on every render; listing again each time would loop.
  const callToolRef = useRef(callTool);
  callToolRef.current = callTool;

  const load = useCallback(async () => {
    const listed = parseSnapshots(await callToolRef.current('list_emulator_snapshots', { format: 'json' }));
    setSnapshots(listed);
    return listed;
  }, []);

  useEffect(() => {
    let current = true;
    setSnapshots(null);
    setStatus('');
    setError('');
    setName('');
    load()
      .then((listed) => { if (current) setName(suggestedSnapshotName(listed)); })
      .catch((failure) => { if (current) setError(errorMessage(failure)); });
    return () => { current = false; };
  }, [deviceId, load]);

  async function save() {
    setStatus('');
    const checked = saveArgs(name, snapshots ?? []);
    if ('error' in checked) {
      setError(checked.error);
      return;
    }
    setError('');
    setBusy(true);
    try {
      replyText(await callTool('save_emulator_snapshot', checked.args), 'reply');
      setStatus(`Saved “${checked.args.name}”.`);
      setName(suggestedSnapshotName(await load()));
    } catch (failure) {
      setError(errorMessage(failure));
    } finally {
      setBusy(false);
    }
  }

  return (
    <section className="mac-card flex flex-col gap-2 px-2.5 py-2" aria-label="Snapshots">
      <h3 className="text-[11px] text-secondary">Snapshots</h3>
      {snapshots === null && !error && <p className="text-[12px] text-secondary">Loading…</p>}
      {snapshots !== null && snapshots.length === 0 && (
        <p className="text-[12px] text-secondary">No snapshots. Save one to come back to this state later.</p>
      )}
      {snapshots !== null && snapshots.length > 0 && (
        <ul className="flex flex-col gap-1.5" aria-label="Saved snapshots">
          {snapshots.map((snapshot) => (
            <li key={snapshot.id} className="flex flex-col min-w-0">
              <span className="text-[12px] text-primary truncate" title={snapshot.name}>{snapshot.name}</span>
              <span className="text-[11px] text-secondary tabular-nums truncate">{snapshotDetail(snapshot)}</span>
            </li>
          ))}
        </ul>
      )}
      {canSave && snapshots !== null && (
        <form
          className="flex items-center gap-1.5"
          onSubmit={(event) => { event.preventDefault(); void save(); }}
        >
          <input
            type="text"
            className="mac-input flex-1 min-w-0"
            aria-label="Snapshot name"
            maxLength={MAX_SNAPSHOT_NAME * 2}
            autoComplete="off"
            value={name}
            disabled={busy}
            onChange={(event) => setName(event.target.value)}
          />
          <button type="submit" className="push-button small" disabled={busy}>
            {busy ? 'Saving…' : 'Save Snapshot'}
          </button>
        </form>
      )}
      <p className="text-[11px] text-secondary">Load and delete snapshots in Tether on the Mac.</p>
      {status && <p className="text-[11px] text-secondary" role="status">{status}</p>}
      {error && <p className="text-[11px] text-error" role="alert">{error}</p>}
    </section>
  );
}
