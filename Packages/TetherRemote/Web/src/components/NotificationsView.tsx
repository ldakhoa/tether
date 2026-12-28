import { Trash2 } from 'lucide-react';
import { DestructiveButton } from '../ui/MacControls.tsx';
import { useEffect, useState } from 'react';
import { clearedNotifications, parseNotifications, type DeliveredNotification } from '../lib/simulatorTools.ts';
import type { InstalledAppEntry } from '../lib/tools.ts';
import { errorMessage, type CallTool, type Device } from '../types.ts';
import { ConfirmEraseDialog } from './DeviceRowDialogs.tsx';

const dateFormat = new Intl.DateTimeFormat(undefined, { dateStyle: 'medium', timeStyle: 'short' });

/** Reads only the selected app when its menu item is opened. */
export function NotificationsView({ app, device, callTool, toolNames, onDone }: {
  app: InstalledAppEntry;
  device: Device;
  callTool: CallTool;
  toolNames: ReadonlySet<string>;
  onDone: () => void;
}) {
  const canList = toolNames.has('list_notifications');
  const canClear = toolNames.has('clear_notifications');
  const { bundleId } = app;
  const [rows, setRows] = useState<DeliveredNotification[] | null>(null);
  const [reading, setReading] = useState(canList);
  const [revision, setRevision] = useState(0);
  const [confirm, setConfirm] = useState(false);
  const [error, setError] = useState('');
  const [status, setStatus] = useState('');

  useEffect(() => {
    if (!canList) {
      setRows(null);
      setReading(false);
      return;
    }
    let current = true;
    async function read() {
      setReading(true);
      setError('');
      try {
        const entries = parseNotifications(await callTool('list_notifications', { bundle_id: bundleId }), bundleId);
        if (current) setRows(entries);
      } catch (failure) {
        if (current) {
          setRows(null);
          setError(errorMessage(failure));
        }
      } finally {
        if (current) setReading(false);
      }
    }
    void read();
    return () => { current = false; };
  }, [bundleId, callTool, canList, revision]);

  async function clear() {
    const count = clearedNotifications(await callTool('clear_notifications', { bundle_id: bundleId }), bundleId);
    setConfirm(false);
    setStatus(`Cleared ${count} ${count === 1 ? 'notification' : 'notifications'}.`);
    setRows(null);
    // The app may have delivered another notification since the clear.
    setRevision((value) => value + 1);
  }

  return (
    <div className="flex flex-1 flex-col min-h-0 gap-2">
      <header className="flex flex-none items-start gap-2">
        <div className="flex-1 min-w-0">
          <h3 className="text-[12.5px] font-semibold text-primary">Delivered Notifications</h3>
          <p className="text-[11px] text-secondary truncate" title={bundleId}>{app.name} · {bundleId}</p>
        </div>
        <button type="button" className="push-button small" onClick={onDone}>Done</button>
      </header>
      <div className="flex items-center gap-2">
        {canList && (
          <button type="button" className="push-button small" disabled={reading}
            onClick={() => { setStatus(''); setRevision((value) => value + 1); }}>Refresh</button>
        )}
        {canClear && (
          <DestructiveButton icon={Trash2} className="small ml-auto" disabled={reading || rows?.length === 0}
            onClick={() => setConfirm(true)}>Clear All…</DestructiveButton>
        )}
      </div>
      {reading && <p className="text-[11px] text-secondary" role="status">Reading notifications…</p>}
      {error && <p className="text-[11px] text-error break-words" role="alert">{error}</p>}
      {status && <p className="text-[11px] text-secondary" role="status">{status}</p>}
      {!reading && !error && rows?.length === 0 && <p className="text-[11.5px] text-secondary">No delivered notifications.</p>}
      {rows && rows.length > 0 && (
        <ul className="mac-card min-h-0 overflow-y-auto thin-scroll divide-y divide-separator select-text">
          {rows.map((row) => (
            <li key={row.id} className="px-2.5 py-2 break-words text-[11.5px]">
              <p className="font-medium">{row.title || app.name || bundleId}</p>
              {row.subtitle && <p className="text-secondary">{row.subtitle}</p>}
              {row.body && <p className="mt-0.5 whitespace-pre-wrap">{row.body}</p>}
              <time dateTime={row.date} className="text-[10.5px] text-secondary">{dateFormat.format(new Date(row.date))}</time>
            </li>
          ))}
        </ul>
      )}
      {canClear && (
        <ConfirmEraseDialog id="clear-notifications" kind="clearNotifications" target={confirm ? bundleId : undefined}
          prompt={{
            title: `Clear delivered notifications for “${app.name || bundleId}”?`,
            message: `All delivered notifications for ${bundleId} on “${device.name}” will be removed. This can’t be undone.`,
            button: 'Clear All', busyLabel: 'Clearing…',
          }}
          onClose={() => setConfirm(false)} onConfirm={clear} />
      )}
    </div>
  );
}
