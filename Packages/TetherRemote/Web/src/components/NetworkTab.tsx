// The Network tab: the requests the shown device makes through Tether's capture proxy, as the
// Mac's Network tab shows them. Starts and stops capture, follows the list while capturing
// (asking only for what changed, so rows that did not change are not drawn again), filters it,
// shows one request's headers, query, bodies and timing, and sets network conditions. The
// parsing and text live in lib/network.ts; what it copies (to this browser's clipboard) and saves
// (through this browser, a HAR file and bodies) in lib/networkExport.ts.

import { AlertTriangle, ArrowLeft, Check, Copy, Download, Link, Network, Pause, Play, Share, Square, Trash2, Turtle } from 'lucide-react';
import { memo, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import type { ReactElement, UIEvent } from 'react';
import {
  BODY_FIRST_BYTES,
  BODY_MAX_BYTES,
  NETWORK_PAGE_LIMIT,
  NETWORK_POLL_MS,
  bodyView,
  canReadMore,
  captureLabel,
  changesSince,
  conditionsArgs,
  conditionsChoice,
  countLabel,
  filterRequests,
  formatBytes,
  formatDurationMs,
  mergeRequests,
  needsFullReload,
  networkUnavailable,
  parseNetworkDetail,
  parseNetworkPage,
  parseNetworkStatus,
  queryItems,
  replaceRequests,
  rowStatus,
  showsRelaunchHint,
  statusDescription,
  statusTone,
  switchOnChoice,
  timeLabel,
  typeLabel,
} from '../lib/network.ts';
import { bodyFileName, harDocument, harFileName, headerLine, headerLines, mapLimit, savedBody } from '../lib/networkExport.ts';
import { copyText, saveBlob } from '../lib/saving.ts';
import { MacContextMenu, MacMenuItem } from '../ui/MacMenu.tsx';
import type {
  CustomConditions,
  NetworkBody,
  NetworkDetail,
  NetworkEntry,
  NetworkHeader,
  NetworkImage,
  NetworkStatus,
  NetworkUnavailable,
  StatusTone,
} from '../lib/network.ts';
import { parseForegroundAppName } from '../lib/apps.ts';
import { replyText } from '../lib/tools.ts';
import { errorMessage } from '../types.ts';
import type { CallTool, Device } from '../types.ts';
import { MacCollapsibleCard } from '../ui/MacCollapsible.tsx';
import { DestructiveButton, MacFilterField, MacSegmentedControl } from '../ui/MacControls.tsx';
import { MacSelect } from '../ui/MacSelect.tsx';
import { MacSwitch } from '../ui/MacSwitch.tsx';
import { MacTooltip } from '../ui/MacTooltip.tsx';

type Phase =
  | { kind: 'loading' }
  | { kind: 'ready' }
  | { kind: 'unavailable'; reason: NetworkUnavailable }
  | { kind: 'error'; message: string };

/** While capture is off, how many poll ticks pass between looks at the Mac's status. */
const IDLE_STATUS_TICKS = 3;
/** While capturing, how many poll ticks pass between looks at the status (conditions, traffic). */
const CAPTURING_STATUS_TICKS = 5;

const TONE_CLASSES: Record<StatusTone, string> = {
  success: 'text-success',
  redirect: 'text-secondary',
  warning: 'text-warning',
  error: 'text-error',
  pending: 'text-tertiary',
  tunnel: 'text-secondary',
};

const isStale = (failure: unknown) => failure instanceof Error && failure.name === 'StaleReply';

interface NetworkTabProps {
  callTool: CallTool;
  device: Device;
  /** False while another tab is shown: the list stays as it is and nothing is asked for. */
  active: boolean;
  /** Whether the host lets this page find the app in front and launch it again. */
  canRelaunch: boolean;
}

export function NetworkTab({ callTool, device, active, canRelaunch }: NetworkTabProps) {
  const [phase, setPhase] = useState<Phase>({ kind: 'loading' });
  const [status, setStatus] = useState<NetworkStatus | null>(null);
  const [entries, setEntries] = useState<readonly NetworkEntry[]>([]);
  const [recorded, setRecorded] = useState(0);
  const [oldestId, setOldestId] = useState<number | null>(null);
  const [filter, setFilter] = useState('');
  const [errorsOnly, setErrorsOnly] = useState(false);
  const [paused, setPaused] = useState(false);
  const [newWhilePaused, setNewWhilePaused] = useState(0);
  const [selectedId, setSelectedId] = useState<number | null>(null);
  const [busy, setBusy] = useState<'' | 'start' | 'stop' | 'clear' | 'earlier' | 'export' | 'relaunch'>('');
  const [notice, setNotice] = useState('');
  /** The app the hint's button launched again, to say so until its requests arrive. */
  const [relaunched, setRelaunched] = useState('');

  const nowRef = useRef<string | null>(null);
  const entriesRef = useRef(entries);
  const statusRef = useRef(status);
  const pausedRef = useRef(paused);
  const inFlightRef = useRef(false);
  const listRef = useRef<HTMLUListElement>(null);
  const followRef = useRef(true);
  const savedScrollRef = useRef<number | null>(null);
  const prependRef = useRef<{ height: number; top: number } | null>(null);
  entriesRef.current = entries;
  statusRef.current = status;
  pausedRef.current = paused;

  const readStatus = useCallback(async () => {
    try {
      const next = parseNetworkStatus(await callTool('network_status', { format: 'json' }));
      setStatus(next);
      setPhase((current) => (current.kind === 'ready' ? current : { kind: 'ready' }));
      return next;
    } catch (failure) {
      if (isStale(failure)) return null;
      const message = errorMessage(failure);
      const reason = networkUnavailable(message);
      if (reason) setPhase({ kind: 'unavailable', reason });
      else setPhase((current) => (current.kind === 'ready' ? current : { kind: 'error', message }));
      setNotice(message);
      return null;
    }
  }, [callTool]);

  const reloadList = useCallback(async () => {
    const page = parseNetworkPage(await callTool('network_requests', { format: 'json', limit: NETWORK_PAGE_LIMIT }));
    nowRef.current = page.now;
    setEntries((current) => replaceRequests(current, page.requests));
    setRecorded(page.recorded);
    setOldestId(page.oldestId);
  }, [callTool]);

  const load = useCallback(async () => {
    setPhase({ kind: 'loading' });
    setNotice('');
    const next = await readStatus();
    if (!next) return;
    try {
      await reloadList();
    } catch (failure) {
      if (!isStale(failure)) setNotice(errorMessage(failure));
    }
  }, [readStatus, reloadList]);

  // Read the status the first time the tab is shown for this device.
  const loadedRef = useRef(false);
  useEffect(() => {
    if (!active || loadedRef.current) return;
    loadedRef.current = true;
    void load();
  }, [active, load]);

  /** One tick of following the capture: what changed, or how many arrived while paused. */
  const poll = useCallback(async (tick: number) => {
    if (inFlightRef.current) return;
    inFlightRef.current = true;
    try {
      const capturing = statusRef.current?.capturing ?? false;
      const statusTicks = capturing ? CAPTURING_STATUS_TICKS : IDLE_STATUS_TICKS;
      if (tick % statusTicks === 0) {
        const next = await readStatus();
        if (next?.capturing && !capturing) {
          await reloadList();
          return;
        }
      }
      if (!capturing) return;
      if (pausedRef.current) {
        const newest = entriesRef.current.at(-1)?.id ?? 0;
        const page = parseNetworkPage(await callTool('network_requests', { format: 'json', after_id: newest, limit: 1 }));
        setNewWhilePaused(page.matching);
        return;
      }
      if (!nowRef.current) {
        await reloadList();
        return;
      }
      const page = parseNetworkPage(await callTool('network_requests', changesSince(nowRef.current)));
      if (needsFullReload(entriesRef.current, page)) {
        await reloadList();
      } else {
        nowRef.current = page.now;
        setEntries((current) => mergeRequests(current, page.requests, page.oldestId));
        setRecorded(page.recorded);
        setOldestId(page.oldestId);
      }
      if (page.capturing === false) await readStatus();
      setNotice('');
    } catch (failure) {
      if (isStale(failure)) return;
      const message = errorMessage(failure);
      if (networkUnavailable(message)) setPhase({ kind: 'unavailable', reason: networkUnavailable(message)! });
      setNotice(message);
    } finally {
      inFlightRef.current = false;
    }
  }, [callTool, readStatus, reloadList]);

  const pollRef = useRef(poll);
  pollRef.current = poll;

  useEffect(() => {
    if (!active || phase.kind !== 'ready') return;
    let tick = 0;
    const timer = setInterval(() => {
      if (document.visibilityState !== 'visible') return;
      tick += 1;
      void pollRef.current(tick);
    }, NETWORK_POLL_MS);
    return () => clearInterval(timer);
  }, [active, phase.kind]);

  async function run(action: 'start' | 'stop' | 'clear', tool: string) {
    setBusy(action);
    setNotice('');
    try {
      replyText(await callTool(tool), 'reply');
      if (action === 'clear') {
        nowRef.current = null;
        setSelectedId(null);
        setEntries([]);
        setNewWhilePaused(0);
        followRef.current = true;
      }
      const next = await readStatus();
      if (action !== 'stop' && next) await reloadList();
    } catch (failure) {
      if (!isStale(failure)) setNotice(errorMessage(failure));
    } finally {
      setBusy('');
    }
  }

  /** Launches the app in front again, so that it starts on the proxy and its requests show. */
  async function relaunchFrontApp() {
    setBusy('relaunch');
    setNotice('');
    setRelaunched('');
    try {
      const front = parseForegroundAppName(replyText(await callTool('get_foreground_app'), 'foreground app'));
      if (!front) {
        setNotice(`No app is in front on ${device.name}. Open the app whose requests you want to see, then relaunch it.`);
        return;
      }
      replyText(await callTool('launch_app', { bundle_id: front.bundleId, terminate_running: true }), 'relaunch reply');
      setRelaunched(front.name);
    } catch (failure) {
      if (!isStale(failure)) setNotice(errorMessage(failure));
    } finally {
      setBusy('');
    }
  }

  async function loadEarlier() {
    const first = entriesRef.current[0];
    if (!first) return;
    setBusy('earlier');
    try {
      const page = parseNetworkPage(await callTool('network_requests', {
        format: 'json', before_id: first.id, limit: NETWORK_PAGE_LIMIT,
      }));
      const list = listRef.current;
      if (list) prependRef.current = { height: list.scrollHeight, top: list.scrollTop };
      setEntries((current) => mergeRequests(current, page.requests, page.oldestId));
      setOldestId(page.oldestId);
    } catch (failure) {
      if (!isStale(failure)) setNotice(errorMessage(failure));
    } finally {
      setBusy('');
    }
  }

  const visible = useMemo(() => filterRequests(entries, filter, errorsOnly), [entries, filter, errorsOnly]);
  const selected = selectedId === null ? null : entries.find((entry) => entry.id === selectedId) ?? null;

  // Keep the newest request in view while the list is scrolled to its end, keep the rows in
  // place when earlier ones are added above, and come back to where the list was after a detail.
  useLayoutEffect(() => {
    const list = listRef.current;
    if (!list || selected) return;
    if (savedScrollRef.current !== null) {
      list.scrollTop = savedScrollRef.current;
      savedScrollRef.current = null;
    } else if (prependRef.current) {
      list.scrollTop = prependRef.current.top + (list.scrollHeight - prependRef.current.height);
      prependRef.current = null;
    } else if (followRef.current) {
      list.scrollTop = list.scrollHeight;
    }
  }, [visible, selected]);

  function handleScroll(event: UIEvent<HTMLUListElement>) {
    const list = event.currentTarget;
    followRef.current = list.scrollHeight - list.scrollTop - list.clientHeight < 24;
  }

  // Export HAR…: the requests shown, each read again for its headers and bodies, written into a
  // HAR file this browser saves. Nothing is written on the Mac.
  async function exportHAR() {
    const shown = [...visible];
    if (shown.length === 0) return;
    setBusy('export');
    setNotice('');
    try {
      const read = await mapLimit(shown, 4, async (entry) => {
        try {
          const detail = parseNetworkDetail(await callTool('network_request', {
            id: entry.id, format: 'json', body: 'both', max_body_bytes: BODY_MAX_BYTES,
          }));
          return { entry, detail };
        } catch (failure) {
          if (isStale(failure)) throw failure;
          return { entry, detail: null };
        }
      });
      const json = JSON.stringify(harDocument(read), null, 2);
      saveBlob(new Blob([json], { type: 'application/json' }), harFileName(device.name));
    } catch (failure) {
      if (!isStale(failure)) setNotice(`No HAR file. ${errorMessage(failure)}`);
    } finally {
      setBusy('');
    }
  }

  const copyCurlFor = useCallback(async (id: number) => {
    try {
      const detail = parseNetworkDetail(await callTool('network_request', { id, format: 'json', body: 'none', curl: true }));
      if (detail.curl) await copyText(detail.curl);
    } catch (failure) {
      if (!isStale(failure)) setNotice(errorMessage(failure));
    }
  }, [callTool]);

  const openRequest = useCallback((id: number) => {
    savedScrollRef.current = listRef.current?.scrollTop ?? null;
    setSelectedId(id);
  }, []);

  function closeRequest() {
    const id = selectedId;
    setSelectedId(null);
    requestAnimationFrame(() => {
      listRef.current?.querySelector<HTMLButtonElement>(`[data-request-id="${id}"]`)?.focus();
    });
  }

  if (phase.kind === 'loading') {
    return <Placeholder title="Network" text="Reading the capture status…" busy />;
  }
  if (phase.kind === 'unavailable') {
    return phase.reason !== 'unsupported' ? (
      <Placeholder
        title="Network Capture Is Off"
        text={phase.reason === 'off'
          ? 'To see this device’s traffic here, turn on Allow Network Capture in the Browser in the Remote pane of Tether’s settings on the Mac.'
          : <>To see this device’s traffic here, restart the host with <code className="whitespace-nowrap">tether serve --browser-network-capture</code>. Captured traffic shows passwords and tokens as the device’s apps send them, to every paired browser.</>}
        action={<button type="button" className="push-button small" onClick={() => void load()}>Check Again</button>}
      />
    ) : (
      <Placeholder title="Network Capture Unavailable" text="This host does not offer network capture to the browser." />
    );
  }
  if (phase.kind === 'error') {
    return (
      <Placeholder
        title="Cannot Read the Capture"
        text={phase.message}
        error
        action={<button type="button" className="push-button small" onClick={() => void load()}>Try Again</button>}
      />
    );
  }

  const capturing = status?.capturing ?? false;
  const physical = device.kind === 'physical';
  const filtering = Boolean(filter.trim()) || errorsOnly;
  const hasEarlier = entries.length > 0 && oldestId !== null && entries[0].id > oldestId;

  if (selected) {
    return (
      <RequestDetail
        key={selected.id}
        entry={selected}
        callTool={callTool}
        deviceName={device.name}
        onBack={closeRequest}
      />
    );
  }

  if (!capturing && entries.length === 0) {
    return (
      <Placeholder
        icon
        title="Network Capture"
        text={physical
          ? `A browser can start capture only on a simulator or an emulator. Start it for ${device.name} on the host Mac, from the Network tab of Tether or with tether network start, and its requests appear here.`
          : `See the requests ${device.name} makes, with their headers, bodies and timing. Tether routes its traffic through a proxy on the Mac and reads HTTPS with a certificate of its own.`}
        notice={notice}
        action={!physical && (
          <button type="button" className="push-button primary" disabled={busy !== ''} onClick={() => void run('start', 'network_start')}>
            {busy === 'start' ? 'Starting…' : 'Start Capture'}
          </button>
        )}
      />
    );
  }

  let empty = '';
  let emptyDetail = '';
  if (visible.length === 0) {
    if (entries.length > 0) {
      empty = 'No Results';
      emptyDetail = errorsOnly && !filter.trim() ? 'No request failed.' : 'No request matches the filter.';
    } else if (capturing) {
      empty = 'Waiting for Requests';
      emptyDetail = paused ? 'The list is paused.' : `Requests appear here as ${device.name} makes them.`;
    } else {
      empty = 'No Requests';
    }
  }

  return (
    <div className="flex flex-1 flex-col gap-2 min-h-0" data-network-capturing={capturing}>
      <div className="inspector-bar flex flex-none items-center gap-1.5">
        <MacFilterField
          id="network-filter"
          value={filter}
          placeholder="Filter"
          ariaLabel="Filter requests by URL, method or status"
          onChange={setFilter}
        />
        <MacTooltip label="Errors Only">
          <button
            type="button"
            className={`grid place-items-center flex-none w-7 h-7 rounded-full border-0 bg-transparent hover:bg-hover active:bg-pressed transition-colors ${
              errorsOnly ? 'text-accent' : 'text-secondary hover:text-primary'
            }`}
            aria-label="Errors Only"
            aria-pressed={errorsOnly}
            onClick={() => setErrorsOnly((value) => !value)}
          >
            <AlertTriangle className="w-3.5 h-3.5" strokeWidth={1.9} aria-hidden />
          </button>
        </MacTooltip>
      </div>

      {showsRelaunchHint(status) && (
        <div className="flex flex-none items-center gap-2 px-1">
          <p className="flex-1 min-w-0 text-[11px] text-secondary" role="note">
            {relaunched
              ? `Relaunched ${relaunched}. Its requests show here as it makes them.`
              : 'If an app’s traffic is missing, try relaunching it.'}
          </p>
          {canRelaunch && (
            <MacTooltip label="Quit the app in front and open it again">
              <button
                type="button"
                id="network-relaunch"
                className="push-button small flex-none"
                disabled={busy !== ''}
                onClick={() => void relaunchFrontApp()}
              >
                {busy === 'relaunch' ? 'Relaunching…' : 'Relaunch App'}
              </button>
            </MacTooltip>
          )}
        </div>
      )}
      {capturing && status?.routing === 'manual' && status.certificateStep && (
        <p className="flex-none px-1 text-[11px] text-secondary" role="note">{status.certificateStep}</p>
      )}

      {capturing && status && (
        <ConditionsCard status={status} callTool={callTool}
          deviceName={device.name} onChanged={readStatus} />
      )}

      <div className="mac-card inspector-list flex flex-1 flex-col min-h-0 overflow-hidden">
        <RequestMenu
          entries={visible}
          onCopyCurl={copyCurlFor}
          list={(
            <ul
              ref={listRef}
              id="network-list"
              className="flex-1 min-h-0 m-0 p-1 overflow-auto thin-scroll list-none"
              aria-label="Requests"
              onScroll={handleScroll}
            >
              {hasEarlier && !filtering && (
                <li className="flex justify-center py-1">
                  <button type="button" className="push-button small" disabled={busy !== ''} onClick={() => void loadEarlier()}>
                    {busy === 'earlier' ? 'Reading…' : 'Show Earlier Requests'}
                  </button>
                </li>
              )}
              {empty && (
                <li className="flex flex-col items-center gap-1 px-3 py-8 text-center">
                  <span className="text-[12.5px] font-semibold text-secondary">{empty}</span>
                  {emptyDetail && <span className="text-[11px] text-secondary">{emptyDetail}</span>}
                </li>
              )}
              {visible.map((entry) => (
                <RequestRow key={entry.id} entry={entry} onOpen={openRequest} />
              ))}
            </ul>
          )}
        />
      </div>

      {notice && <p className="flex-none px-1 text-[11px] text-error break-words" role="alert">{notice}</p>}

      <footer className="inspector-footer flex flex-none items-center gap-1 min-h-[36px] mt-auto -mx-3 pl-3.5 pr-2 py-1 border-t border-separator">
        <span className="inspector-status flex-1 min-w-0 text-[11px] text-secondary truncate" role="status" id="network-status">
          <span className={capturing && !paused ? 'text-primary' : ''}>{captureLabel(status, paused, newWhilePaused)}</span>
          <span id="network-count">
            {countLabel(visible.length, entries.length, filtering)}
            {recorded > entries.length && !filtering ? ` (${recorded.toLocaleString('en-US')} recorded)` : ''}
          </span>
        </span>
        {capturing && (
          <FooterButton label={paused ? 'Resume' : 'Pause'} onClick={() => {
            setPaused((value) => !value);
            setNewWhilePaused(0);
          }}>
            {paused ? <Play className="w-3.5 h-3.5" strokeWidth={1.9} aria-hidden /> : <Pause className="w-3.5 h-3.5" strokeWidth={1.9} aria-hidden />}
          </FooterButton>
        )}
        <FooterButton
          label={busy === 'export' ? 'Exporting…' : 'Export HAR…'}
          disabled={busy !== '' || visible.length === 0}
          onClick={() => void exportHAR()}
        >
          <Share className="w-3.5 h-3.5" strokeWidth={1.8} aria-hidden />
        </FooterButton>
        <MacTooltip label="Clear" side="top">
          <DestructiveButton icon={Trash2} className="size-7!" aria-label="Clear"
            disabled={busy !== '' || (entries.length === 0 && recorded === 0)} onClick={() => void run('clear', 'network_clear')} />
        </MacTooltip>
        {capturing ? (
          <FooterButton label="Stop Capture" disabled={busy !== ''} onClick={() => void run('stop', 'network_stop')}>
            <Square className="w-3 h-3" strokeWidth={2.2} fill="currentColor" aria-hidden />
          </FooterButton>
        ) : !physical && (
          <FooterButton label="Start Capture" disabled={busy !== ''} onClick={() => void run('start', 'network_start')}>
            <Play className="w-3.5 h-3.5" strokeWidth={1.9} fill="currentColor" aria-hidden />
          </FooterButton>
        )}
      </footer>
    </div>
  );
}

function FooterButton({ label, disabled, onClick, children }: {
  label: string;
  disabled?: boolean;
  onClick: () => void;
  children: React.ReactNode;
}) {
  return (
    <MacTooltip label={label} side="top">
      <button
        type="button"
        className="grid place-items-center flex-none w-7 h-7 rounded-full border-0 bg-transparent text-secondary hover:text-primary hover:bg-hover active:bg-pressed disabled:opacity-40 transition-colors"
        aria-label={label}
        disabled={disabled}
        onClick={onClick}
      >
        {children}
      </button>
    </MacTooltip>
  );
}

function Placeholder({ title, text, icon, busy, error, notice, action }: {
  title: string;
  text: React.ReactNode;
  icon?: boolean;
  busy?: boolean;
  error?: boolean;
  notice?: string;
  action?: React.ReactNode;
}) {
  return (
    <div className="flex flex-1 flex-col items-center justify-center gap-2 px-4 py-8 text-center" role={busy ? 'status' : undefined}>
      {icon && <Network className="w-7 h-7 text-tertiary" strokeWidth={1.5} aria-hidden />}
      <h3 className="text-[13px] font-semibold text-primary">{title}</h3>
      <p className={`max-w-[280px] text-[11.5px] leading-snug break-words ${error ? 'text-error' : 'text-secondary'}`}>{text}</p>
      {notice && <p className="max-w-[280px] text-[11px] text-error break-words" role="alert">{notice}</p>}
      {action}
    </div>
  );
}

// MARK: List

/**
 * Copy URL and Copy as cURL for the row under the press, as the Mac's row menu has them. All rows
 * share this menu: with one for each row, showing and clearing a long list took twice as long.
 */
function RequestMenu({ entries, list, onCopyCurl }: {
  entries: readonly NetworkEntry[];
  list: ReactElement;
  onCopyCurl: (id: number) => void;
}) {
  const pressedRef = useRef<number | null>(null);
  const [chosen, setChosen] = useState<NetworkEntry | null>(null);
  const [open, setOpen] = useState(false);
  const current = open ? entries.find((entry) => entry.id === chosen?.id) : undefined;
  // The row can leave the list (cleared, filtered away, pushed out) while its menu is open.
  if (open && !current) setOpen(false);
  // While the menu fades out it still shows what it was opened for.
  const entry = current ?? chosen;
  return (
    <MacContextMenu
      trigger={list}
      opensOn={(element) => {
        const id = element.closest<HTMLElement>('[data-request-id]')?.dataset.requestId;
        pressedRef.current = id === undefined ? null : Number(id);
        return id !== undefined;
      }}
      open={open}
      onOpenChange={(next) => {
        if (next) setChosen(entries.find((item) => item.id === pressedRef.current) ?? null);
        setOpen(next);
      }}
    >
      {entry && (
        <>
          <MacMenuItem label="Copy URL" onClick={() => void copyText(entry.url)} />
          <MacMenuItem label="Copy as cURL" disabled={entry.kind === 'tunnel'} onClick={() => onCopyCurl(entry.id)} />
        </>
      )}
    </MacContextMenu>
  );
}

const RequestRow = memo(function RequestRow({ entry, onOpen }: {
  entry: NetworkEntry;
  onOpen: (id: number) => void;
}) {
  const tunnel = entry.kind === 'tunnel';
  // The host gives way first when the column is narrow; type, size and duration stay whole.
  const facts = [
    typeLabel(entry.mediaType),
    entry.responseBodySize > 0 ? formatBytes(entry.responseBodySize) : '',
    entry.durationMs !== null ? formatDurationMs(entry.durationMs) : '',
  ].filter(Boolean).join(' · ');
  return (
    <li>
      <button
        type="button"
        data-request-id={entry.id}
        className="flex w-full flex-col gap-0.5 px-2 py-1.5 rounded-[7px] border-0 bg-transparent text-left hover:bg-hover active:bg-pressed focus-visible:bg-selection transition-colors"
        title={entry.url}
        onClick={() => onOpen(entry.id)}
      >
        <span className="flex w-full items-baseline gap-1.5 min-w-0">
          <span className="flex-none font-mono text-[10px] font-semibold text-secondary">{tunnel ? 'TLS' : entry.method}</span>
          <span className="flex-1 min-w-0 truncate font-mono text-[11px] text-primary">{tunnel ? entry.host : entry.path || '/'}</span>
          <span className={`flex-none text-[11px] font-medium tabular-nums ${TONE_CLASSES[statusTone(entry)]}`}>{rowStatus(entry)}</span>
        </span>
        <span className="flex w-full items-center gap-1.5 min-w-0 text-[10.5px] text-secondary">
          {entry.conditions && (
            <Turtle className="w-3 h-3 flex-none text-warning" strokeWidth={1.9} aria-label={`Slowed by ${entry.conditions}`} />
          )}
          <span className="flex flex-1 min-w-0">
            <span className="min-w-0 truncate">{tunnel ? 'Encrypted, not read' : entry.host}</span>
            {!tunnel && facts && <span className="flex-none whitespace-pre">{` · ${facts}`}</span>}
          </span>
          <span className="flex-none tabular-nums text-tertiary">{timeLabel(entry.startedAt)}</span>
        </span>
      </button>
    </li>
  );
});

// MARK: Conditions

function ConditionsCard({ status, callTool, deviceName, onChanged }: {
  status: NetworkStatus;
  callTool: CallTool;
  deviceName: string;
  onChanged: () => Promise<unknown>;
}) {
  const summary = status.conditions?.summary ?? '';
  const initial = useMemo(() => conditionsChoice(status), [summary, status.conditions?.label]);
  const [choice, setChoice] = useState(initial.choice);
  const [custom, setCustom] = useState<CustomConditions>(initial.custom);
  const [hosts, setHosts] = useState(status.conditions?.hosts.join(', ') ?? '');
  const [applying, setApplying] = useState(false);
  const [error, setError] = useState('');
  // Follow conditions changed elsewhere (on the Mac, or by an agent) without closing the card.
  useEffect(() => {
    setChoice(initial.choice);
    setCustom(initial.custom);
    setHosts(status.conditions?.hosts.join(', ') ?? '');
  }, [initial]);
  const options = useMemo(() => [
    { value: 'off', label: 'Off' },
    ...status.presets.filter((preset) => preset.id !== 'off').map((preset) => ({ value: preset.id, label: preset.title })),
    { value: 'custom', label: 'Custom' },
  ], [status.presets]);

  async function apply(nextChoice = choice) {
    setError('');
    let args: Record<string, unknown>;
    try {
      args = conditionsArgs(nextChoice, custom, hosts);
    } catch (failure) {
      setError(errorMessage(failure));
      return;
    }
    setApplying(true);
    try {
      replyText(await callTool('network_set_conditions', args), 'reply');
      await onChanged();
    } catch (failure) {
      if (!isStale(failure)) setError(errorMessage(failure));
    } finally {
      setApplying(false);
    }
  }

  const on = status.conditions !== null;
  const field = (key: keyof CustomConditions, label: string, unit: string) => (
    <label className="flex flex-col gap-0.5 text-[11px] text-secondary min-w-0">
      {label}
      <span className="flex items-center gap-1">
        <input
          type="text"
          inputMode="numeric"
          className="mac-input w-full min-w-0"
          value={custom[key]}
          placeholder="—"
          aria-label={`${label} in ${unit}`}
          onChange={(event) => setCustom((current) => ({ ...current, [key]: event.target.value }))}
        />
        <span className="flex-none text-tertiary">{unit}</span>
      </span>
    </label>
  );

  return (
    <div className="flex-none">
      <MacCollapsibleCard
        title="Network Conditions"
        ariaLabelledBy="network-conditions-title"
        summary={on ? status.conditions!.label : 'Off'}
        icon={<Turtle className={`w-3.5 h-3.5 ${on ? 'text-warning' : ''}`} strokeWidth={1.8} aria-hidden />}
        action={(
          <MacSwitch
            id="network-conditions-switch"
            ariaLabel="Network conditions"
            checked={on}
            disabled={applying}
            onCheckedChange={(checked) => {
              const next = checked ? (choice === 'off' ? switchOnChoice(status.presets) : choice) : 'off';
              setChoice(next);
              if (next !== 'custom') void apply(next);
            }}
          />
        )}
      >
        <MacSelect
          variant="boxed"
          ariaLabel="Network conditions preset"
          value={choice}
          options={options}
          disabled={applying}
          onValueChange={(next) => {
            setChoice(next);
            if (next !== 'custom') void apply(next);
          }}
        />
        {choice === 'custom' && (
          <div className="grid grid-cols-2 gap-2">
            {field('latency', 'Latency', 'ms')}
            {field('failure', 'Failure Rate', '%')}
            {field('download', 'Download', 'kbit/s')}
            {field('upload', 'Upload', 'kbit/s')}
          </div>
        )}
        {choice !== 'off' && (
          <label className="flex flex-col gap-0.5 text-[11px] text-secondary">
            Hosts
            <input
              type="text"
              className="mac-input w-full"
              value={hosts}
              placeholder="All hosts"
              spellCheck={false}
              autoComplete="off"
              onChange={(event) => setHosts(event.target.value)}
            />
          </label>
        )}
        {choice !== 'off' && (
          <div className="flex justify-end">
            <button type="button" className="push-button small" disabled={applying} onClick={() => void apply()}>
              {applying ? 'Applying…' : 'Apply'}
            </button>
          </div>
        )}
        {on && (
          <p className="text-[11px] leading-snug text-secondary">
            {`On: ${status.conditions!.summary}. Applies only to ${deviceName}’s traffic through Tether’s proxy, until capture stops. Requests it slows or fails are marked with a tortoise.`}
          </p>
        )}
      </MacCollapsibleCard>
      {error && <p className="mt-1 px-1 text-[11px] text-error break-words" role="alert">{error}</p>}
    </div>
  );
}

// MARK: Detail

const PARTS = [
  { value: 'request', label: 'Request' },
  { value: 'response', label: 'Response' },
] as const;

function RequestDetail({ entry, callTool, deviceName, onBack }: {
  entry: NetworkEntry;
  callTool: CallTool;
  deviceName: string;
  onBack: () => void;
}) {
  const [detail, setDetail] = useState<NetworkDetail | null>(null);
  const [error, setError] = useState('');
  const [part, setPart] = useState<'request' | 'response'>('response');
  const [maxBytes, setMaxBytes] = useState(BODY_FIRST_BYTES);
  const [copied, setCopied] = useState(false);

  // Read again whenever the list sees the request change (a response arriving, the end).
  useEffect(() => {
    let current = true;
    callTool('network_request', { id: entry.id, format: 'json', body: 'both', max_body_bytes: maxBytes, curl: true })
      .then((result) => {
        if (!current) return;
        setDetail(parseNetworkDetail(result));
        setError('');
      })
      .catch((failure) => {
        if (current && !isStale(failure)) setError(errorMessage(failure));
      });
    return () => { current = false; };
  }, [callTool, entry, maxBytes]);

  function copyCurl() {
    if (!detail?.curl) return;
    navigator.clipboard?.writeText(detail.curl).then(() => {
      setCopied(true);
      setTimeout(() => setCopied(false), 1600);
    }).catch(() => {});
  }

  const [bodyNote, setBodyNote] = useState('');

  // Save Body…: the body shown, as far as the page may read it (256 KB), saved by this browser.
  async function saveBody() {
    setBodyNote('');
    try {
      let read = detail;
      const current = part === 'request' ? read?.requestBody : read?.responseBody;
      if (!read || (current && canReadMore(current, maxBytes))) {
        read = parseNetworkDetail(await callTool('network_request', {
          id: entry.id, format: 'json', body: part, max_body_bytes: BODY_MAX_BYTES,
        }));
      }
      const saved = part === 'request'
        ? savedBody(read.requestBody, read.requestImage)
        : savedBody(read.responseBody, read.responseImage);
      if (!saved) {
        setBodyNote('The page cannot save this body: Tether sends only text and images to the browser.');
        return;
      }
      const name = bodyFileName(part, (part === 'request' ? read.requestBody : read.responseBody)?.mediaType ?? entry.mediaType);
      saveBlob(new Blob([saved.bytes as BlobPart], { type: saved.type }), name);
      if (saved.cut) setBodyNote(`Saved the first part of the ${part} body.`);
    } catch (failure) {
      if (!isStale(failure)) setBodyNote(`Not saved. ${errorMessage(failure)}`);
    }
  }

  const shown = detail ?? { ...entry, requestHeaders: [], responseHeaders: [], requestImage: null, responseImage: null, curl: null };
  const tunnel = entry.kind === 'tunnel';
  const query = queryItems(shown.url);
  const headers = part === 'request' ? shown.requestHeaders : shown.responseHeaders;
  const body = part === 'request' ? shown.requestBody : shown.responseBody;
  const image = part === 'request' ? shown.requestImage : shown.responseImage;

  return (
    <section className="flex flex-1 flex-col gap-2 min-h-0 pb-2" aria-label="Request detail" id="network-detail">
      <div className="flex flex-none items-center justify-between gap-2">
        <button className="push-button small" type="button" autoFocus onClick={onBack}>
          <ArrowLeft className="w-3 h-3" strokeWidth={2} aria-hidden />
          Requests
        </button>
        <div className="flex items-center gap-1.5">
          <MacTooltip label="Copy URL">
            <button className="push-button small px-2" type="button" aria-label="Copy URL" onClick={() => void copyText(shown.url)}>
              <Link className="w-3 h-3" strokeWidth={1.9} aria-hidden />
            </button>
          </MacTooltip>
          {!tunnel && (
            <MacTooltip label={`Save the ${part} body to a file`}>
              <button
                className="push-button small px-2"
                type="button"
                aria-label="Save Body…"
                disabled={(part === 'request' ? entry.requestBodySize : entry.responseBodySize) === 0}
                onClick={() => void saveBody()}
              >
                <Download className="w-3 h-3" strokeWidth={1.9} aria-hidden />
              </button>
            </MacTooltip>
          )}
          {detail?.curl && (
            <button className="push-button small" type="button" onClick={copyCurl}>
              {copied
                ? <Check className="w-3 h-3 text-success" strokeWidth={2.2} aria-hidden />
                : <Copy className="w-3 h-3" strokeWidth={1.85} aria-hidden />}
              {copied ? 'Copied' : 'Copy as cURL'}
            </button>
          )}
        </div>
      </div>

      <div className="flex flex-1 flex-col gap-2.5 min-h-0 overflow-y-auto thin-scroll select-text">
        <header className="px-0.5 break-words">
          <p className="flex items-baseline gap-1.5">
            <span className="font-mono text-[10.5px] font-semibold text-secondary">{tunnel ? 'CONNECT' : entry.method}</span>
            <span className={`text-[11.5px] font-medium ${TONE_CLASSES[statusTone(entry)]}`}>{statusDescription(entry)}</span>
          </p>
          <h3 className="font-mono text-[11.5px] leading-snug text-primary break-all">{shown.url}</h3>
        </header>

        <FactList facts={[
          ['Host', entry.host],
          ['Protocol', entry.httpVersion ?? ''],
          ['Type', entry.mediaType ?? ''],
          ['Started', timeLabel(entry.startedAt)],
          ['Duration', entry.durationMs !== null ? formatDurationMs(entry.durationMs) : (entry.state === 'failed' ? '' : 'In progress')],
          ['Sent', entry.requestBodySize > 0 ? formatBytes(entry.requestBodySize) : ''],
          ['Received', entry.responseBodySize > 0 ? formatBytes(entry.responseBodySize) : ''],
          ['Conditions', entry.conditions ?? ''],
          ['Error', entry.error ?? ''],
        ]} />

        <Timing entry={entry} />

        {tunnel ? (
          <p className="px-1 text-[11.5px] text-secondary">
            {`Not decrypted: Tether passed this connection from ${deviceName} through without reading it, so only its host is known.`}
          </p>
        ) : (
          <>
            <MacSegmentedControl value={part} options={PARTS} ariaLabel="Request or response" onChange={setPart} />
            <HeaderList title="Headers" headers={headers} empty={detail ? 'No headers' : 'Reading…'} copies />
            {part === 'request' && query.length > 0 && <HeaderList title="Query" headers={query} empty="" />}
            <BodySection
              body={detail ? body : undefined}
              image={image}
              part={part}
              state={entry.state}
              reading={!detail}
              canMore={canReadMore(body, maxBytes)}
              onMore={() => setMaxBytes(BODY_MAX_BYTES)}
            />
            {bodyNote && <p className="px-1 text-[11px] text-secondary break-words" role="status">{bodyNote}</p>}
          </>
        )}
        {error && <p className="px-1 text-[11px] text-error break-words" role="alert">{error}</p>}
      </div>
    </section>
  );
}

function FactList({ facts }: { facts: Array<[string, string]> }) {
  const shown = facts.filter(([, value]) => value);
  return (
    <dl className="mac-card m-0 px-2.5 py-1.5 grid grid-cols-[auto_minmax(0,1fr)] gap-x-3 gap-y-1 text-[11px]">
      {shown.map(([name, value]) => (
        <div key={name} className="contents">
          <dt className="text-secondary">{name}</dt>
          <dd className="m-0 text-primary break-words">{value}</dd>
        </div>
      ))}
    </dl>
  );
}

function Timing({ entry }: { entry: NetworkEntry }) {
  const total = entry.durationMs;
  const waiting = entry.timeToResponseMs;
  if (total === null || total <= 0 || waiting === null) return null;
  const waitShare = Math.min(100, Math.max(2, (waiting / total) * 100));
  return (
    <div className="flex flex-col gap-1 px-0.5" aria-label="Timing">
      <h4 className="text-[11px] font-semibold text-secondary">Timing</h4>
      <div className="flex h-1.5 w-full overflow-hidden rounded-full bg-control" aria-hidden>
        <span className="h-full bg-accent/50" style={{ width: `${waitShare}%` }} />
        <span className="h-full bg-accent" style={{ width: `${100 - waitShare}%` }} />
      </div>
      <p className="flex justify-between gap-2 text-[10.5px] text-secondary tabular-nums">
        <span>{`Waiting ${formatDurationMs(waiting)}`}</span>
        <span>{`Receiving ${formatDurationMs(Math.max(0, total - waiting))}`}</span>
      </p>
    </div>
  );
}

function HeaderList({ title, headers, empty, copies }: {
  title: string;
  headers: NetworkHeader[];
  empty: string;
  /** Offers Copy All Headers, and Copy Value and Copy Header on each row, as the Mac does. */
  copies?: boolean;
}) {
  return (
    <div className="flex flex-col gap-1">
      <div className="flex items-center justify-between gap-2 px-0.5">
        <h4 className="text-[11px] font-semibold text-secondary">{title}</h4>
        {copies && headers.length > 0 && (
          <MacTooltip label="Copy all headers">
            <button
              type="button"
              className="grid place-items-center w-5 h-5 rounded-[5px] border-0 bg-transparent text-secondary hover:bg-hover active:bg-pressed"
              aria-label="Copy All Headers"
              onClick={() => void copyText(headerLines(headers))}
            >
              <Copy className="w-3 h-3" strokeWidth={1.85} aria-hidden />
            </button>
          </MacTooltip>
        )}
      </div>
      <div className="mac-card px-2.5 py-1.5">
        {headers.length === 0 ? (
          <p className="text-[11px] text-secondary">{empty}</p>
        ) : (
          <dl className="m-0 flex flex-col gap-1 text-[11px]">
            {headers.map((header, index) => {
              const row = (
                <div className="flex flex-col">
                  <dt className="font-mono text-[10.5px] text-secondary break-all">{header.name}</dt>
                  <dd className="m-0 font-mono text-[10.5px] text-primary break-all">{header.value || '—'}</dd>
                </div>
              );
              return copies ? (
                <MacContextMenu key={`${header.name}-${index}`} trigger={row}>
                  <MacMenuItem label="Copy Value" onClick={() => void copyText(header.value)} />
                  <MacMenuItem label="Copy Header" onClick={() => void copyText(headerLine(header))} />
                </MacContextMenu>
              ) : <div key={`${header.name}-${index}`} className="contents">{row}</div>;
            })}
          </dl>
        )}
      </div>
    </div>
  );
}

function BodySection({ body, image, part, state, reading, canMore, onMore }: {
  body: NetworkBody | null | undefined;
  image: NetworkImage | null;
  part: 'request' | 'response';
  state: NetworkEntry['state'];
  reading: boolean;
  canMore: boolean;
  onMore: () => void;
}) {
  const view = reading ? { kind: 'none' as const, text: 'Reading…' } : bodyView(body, image, part, state);
  return (
    <div className="flex flex-col gap-1">
      <h4 className="px-0.5 text-[11px] font-semibold text-secondary">Body</h4>
      <div className="mac-card px-2.5 py-2">
        {view.kind === 'none' && <p className="text-[11px] text-secondary">{view.text}</p>}
        {view.kind === 'image' && image && <BodyImage image={image} size={body?.size ?? 0} />}
        {(view.kind === 'json' || view.kind === 'text') && (
          <pre className="m-0 font-mono text-[10.5px] leading-relaxed text-primary whitespace-pre-wrap break-words" data-body-kind={view.kind}>
            {view.text}
          </pre>
        )}
        {view.kind === 'binary' && <p className="text-[11px] text-secondary">{view.text}</p>}
        {view.kind !== 'none' && view.notes.map((note) => (
          <p key={note} className="mt-1.5 text-[10.5px] text-secondary">{note}</p>
        ))}
        {canMore && (
          <button type="button" className="push-button small mt-1.5" onClick={onMore}>Show More</button>
        )}
      </div>
    </div>
  );
}

function BodyImage({ image, size }: { image: NetworkImage; size: number }) {
  const [url, setUrl] = useState('');
  const [dimensions, setDimensions] = useState('');
  useEffect(() => {
    const next = URL.createObjectURL(new Blob([image.data as Uint8Array<ArrayBuffer>], { type: image.mimeType }));
    setUrl(next);
    return () => URL.revokeObjectURL(next);
  }, [image]);
  return (
    <figure className="m-0 flex flex-col items-center gap-1.5">
      {url && (
        <img
          src={url}
          alt="Response body"
          className="max-w-full max-h-[220px] object-contain rounded-[4px] [image-rendering:auto]"
          onLoad={(event) => setDimensions(`${event.currentTarget.naturalWidth} × ${event.currentTarget.naturalHeight}`)}
        />
      )}
      <figcaption className="text-[10.5px] text-secondary tabular-nums">
        {[dimensions, formatBytes(size)].filter(Boolean).join(' · ')}
      </figcaption>
    </figure>
  );
}
