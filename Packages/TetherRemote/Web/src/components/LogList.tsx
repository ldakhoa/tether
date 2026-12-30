import { Check, Copy } from 'lucide-react';
import { useState, type ReactNode, type RefObject, type SyntheticEvent } from 'react';
import { shortTime, type LogEntry } from '../lib/tools.ts';
import { forPeople } from '../lib/wording.ts';
import { MacFilterField } from '../ui/MacControls.tsx';
import { MacContextMenu, MacMenuItem } from '../ui/MacMenu.tsx';
import { MacSelect } from '../ui/MacSelect.tsx';
import { MacSwitch } from '../ui/MacSwitch.tsx';
import { MacTooltip } from '../ui/MacTooltip.tsx';

const LOG_LEVEL_OPTIONS = [
  { value: 'debug', label: 'Debug' },
  { value: 'info', label: 'Info' },
  { value: 'notice', label: 'Notice' },
  { value: 'error', label: 'Error' },
  { value: 'fault', label: 'Fault' },
] as const;

const LOG_WINDOW_OPTIONS = [
  { value: '60', label: '1 min' },
  { value: '300', label: '5 min' },
  { value: '900', label: '15 min' },
  { value: '1800', label: '30 min' },
] as const;

// One menu for the log, even for a long stream. Snapshot the text before
// opening it, since Follow can replace the clicked line while the menu is up.
function LogContextMenu({ lines, onCopy, children }: {
  lines: readonly LogEntry[];
  onCopy: (text: string) => void;
  children: ReactNode;
}) {
  const [text, setText] = useState('');
  function rememberLine(event: SyntheticEvent<HTMLDivElement>) {
    const row = event.target instanceof Element ? event.target.closest<HTMLElement>('[data-log-index]') : null;
    const selection = window.getSelection();
    if (selection && !selection.isCollapsed && event.currentTarget.contains(selection.anchorNode)
      && event.currentTarget.contains(selection.focusNode) && (!row || selection.containsNode(row, true))) {
      setText(selection.toString());
    } else {
      setText(row ? lines[Number(row.dataset.logIndex)]?.text ?? '' : '');
    }
  }
  const list = (
    <div className="mac-card inspector-list flex flex-1 flex-col min-h-0 overflow-hidden"
      onContextMenuCapture={rememberLine} onTouchStartCapture={rememberLine}>
      {children}
    </div>
  );
  return (
    <MacContextMenu trigger={list}>
      <MacMenuItem label="Copy" disabled={!text} onClick={() => onCopy(text)} />
    </MacContextMenu>
  );
}

interface LogLines {
  filteredLogs: readonly LogEntry[];
  copyLogs: (text: string) => void;
}

export function LogFilters({
  filteredLogs, copyLogs, logCopy, logsFilter, setLogsFilter, logsLevel, setLogsLevel,
  logsWindow, setLogsWindow, logsFollow, setLogsFollow,
}: LogLines & {
  logCopy: 'copied' | 'failed' | null;
  logsFilter: string;
  setLogsFilter: (query: string) => void;
  logsLevel: string;
  setLogsLevel: (level: string) => void;
  logsWindow: string;
  setLogsWindow: (value: string) => void;
  logsFollow: boolean;
  setLogsFollow: (follow: boolean) => void;
}) {
  return (
    <>
      <div className="inspector-bar flex flex-none items-center gap-1.5">
        <MacFilterField
          id="logs-filter"
          value={logsFilter}
          placeholder="Filter logs"
          ariaLabel="Filter log lines"
          onChange={setLogsFilter}
          accessory={(
            <MacSelect
              variant="popup"
              ariaLabel="Minimum log level"
              value={logsLevel}
              options={LOG_LEVEL_OPTIONS}
              onValueChange={setLogsLevel}
            />
          )}
        />
        <MacTooltip label={logCopy === 'copied' ? 'Copied' : 'Copy Visible Logs'}>
          <button
            type="button"
            aria-label="Copy visible logs"
            disabled={!filteredLogs.length}
            onClick={() => void copyLogs(filteredLogs.map(line => line.text).join('\n'))}
            className="grid place-items-center flex-none w-7 h-7 rounded-full border-0 bg-transparent text-secondary hover:text-primary hover:bg-hover active:bg-pressed disabled:opacity-40 transition-colors"
          >
            {logCopy === 'copied'
              ? <Check className="w-3.5 h-3.5 text-success" strokeWidth={2.2} aria-hidden />
              : <Copy className="w-3.5 h-3.5" strokeWidth={1.85} aria-hidden />}
          </button>
        </MacTooltip>
      </div>

      <div className="flex flex-none items-center gap-1.5 pl-1">
        <MacSelect
          variant="popup"
          ariaLabel="Log time window"
          value={logsWindow}
          options={LOG_WINDOW_OPTIONS}
          onValueChange={setLogsWindow}
        />
        <div className="flex flex-none items-center gap-1.5 ml-auto text-[11px] text-secondary">
          <span>Follow</span>
          <MacSwitch
            id="logs-follow"
            ariaLabel="Follow logs"
            checked={logsFollow}
            onCheckedChange={setLogsFollow}
          />
        </div>
      </div>
    </>
  );
}

export function LogList({
  filteredLogs, copyLogs, logsListRef, tabIndex, handleLogsScroll, logsActive, logsBusy, buildLogs, empty,
}: LogLines & {
  logsListRef: RefObject<HTMLOListElement | null>;
  tabIndex?: number;
  handleLogsScroll?: () => void;
  logsActive: boolean;
  logsBusy?: boolean;
  buildLogs?: boolean;
  empty: string;
}) {
  return (
    <LogContextMenu lines={filteredLogs} onCopy={copyLogs}>
      <ol
        ref={logsListRef}
        id="logs-list"
        tabIndex={tabIndex}
        className="flex-1 min-h-0 m-0 p-1.5 overflow-auto thin-scroll list-none font-mono text-[10.5px] leading-relaxed select-text divide-y divide-separator"
        aria-label="Log lines"
        onScroll={handleLogsScroll}
      >
        {filteredLogs.length === 0 && !logsBusy && (
          <li className="px-2.5 py-6 text-center font-sans text-[11.5px] text-secondary">
            {empty}
          </li>
        )}
        {logsActive && filteredLogs.map((line, index) => (
          line.note ? (
            <li
              key={`note-${index}`}
              className="py-1 px-1 text-secondary italic whitespace-pre-wrap break-words"
              data-log-index={index} data-note="true"
            >
              {forPeople(line.text)}
            </li>
          ) : line.event ? (
            <li key={`${line.time}-${index}`} data-log-index={index} data-event={line.event} title={line.text}
              className="flex items-center gap-2 py-1.5 px-1 text-secondary tabular-nums">
              <span className="text-tertiary">{shortTime(line.time)}</span>
              <span className="font-sans font-medium">{line.message} · PID {line.pid}</span>
              <span aria-hidden="true" className="h-px flex-1 bg-separator" />
            </li>
          ) : (
            <li
              key={`${line.time}-${index}`}
              className="py-1 px-1 whitespace-pre-wrap break-words"
              data-log-index={index} data-level={line.level}
              title={line.time}
            >
              {buildLogs && line.pid !== undefined && line.pid !== filteredLogs[index - 1]?.pid && (
                <div className="py-1 font-sans text-secondary font-medium tabular-nums">{line.process} · PID {line.pid}</div>
              )}
              <span className="text-tertiary tabular-nums">{shortTime(line.time)}</span>
              {' '}
              <span className="text-secondary font-medium">
                {line.subsystem ? `${line.process} (${line.subsystem})` : line.process}
              </span>
              {' '}
              <span
                className={
                  line.level === 'error' || line.level === 'fault'
                    ? 'text-error'
                    : line.level === 'warning'
                      ? 'text-warning'
                      : 'text-primary'
                }
              >
                {line.message}
              </span>
            </li>
          )
        ))}
      </ol>
    </LogContextMenu>
  );
}
