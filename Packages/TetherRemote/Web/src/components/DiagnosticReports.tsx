// Diagnostic Reports view inside the Reports inspector tab: crash/hang/diagnostic list
// with kind filter, chevron disclosure rows, and formatted summary / raw report viewer.

import { AlertTriangle, ArrowLeft, Check, ChevronRight, Copy, Download, FileText } from 'lucide-react';
import { useEffect, useMemo, useRef, useState, type SyntheticEvent } from 'react';
import { copyText, safeFileName, saveBlob } from '../lib/saving.ts';
import { filterReports, parseReport, parseReports } from '../lib/tools.ts';
import { errorMessage } from '../types.ts';
import type { CallTool } from '../types.ts';
import { MacFilterField } from '../ui/MacControls.tsx';
import { MacContextMenu, MacMenuItem } from '../ui/MacMenu.tsx';
import { MacSelect } from '../ui/MacSelect.tsx';
import { MacTooltip } from '../ui/MacTooltip.tsx';
import { Icon } from './Icon.tsx';

interface Report {
  id: string;
  name: string;
  kind?: string;
  process?: string;
  date?: string;
  bundleId?: string;
}

const REPORT_LIMIT = 100;
const KIND_LABELS: Record<string, string> = { crash: 'Crash', hang: 'Hang', diagnostic: 'Diagnostic' };
const KIND_OPTIONS = [
  { value: 'all', label: 'All Reports' },
  { value: 'crash', label: 'Crashes' },
  { value: 'hang', label: 'Hangs' },
  { value: 'diagnostic', label: 'Diagnostics' },
] as const;

const dateFormat = new Intl.DateTimeFormat(undefined, { dateStyle: 'medium', timeStyle: 'short' });

function kindBadgeClasses(kind?: string) {
  if (kind === 'crash') return 'bg-error/14 text-error';
  if (kind === 'hang') return 'bg-warning/14 text-warning';
  return 'bg-control text-secondary';
}

export function DiagnosticReports({ callTool }: { callTool: CallTool }) {
  const [kind, setKind] = useState('all');
  const [filter, setFilter] = useState('');
  const [selected, setSelected] = useState<Report | null>(null);
  const [revision, setRevision] = useState(0);
  const [result, setResult] = useState({ reports: [] as Report[], loading: true, error: '' });
  const selectedButton = useRef<HTMLButtonElement>(null);
  const { saving, saveNote, saveReport } = useReportSave(callTool);
  const visible: Report[] = useMemo(() => filterReports(result.reports, filter), [result.reports, filter]);

  useEffect(() => {
    let current = true;
    setResult({ reports: [], loading: true, error: '' });
    async function load() {
      try {
        const reports = parseReports(await callTool('list_crash_reports', {
          format: 'json', kind, limit: REPORT_LIMIT,
        }));
        if (current) setResult({ reports, loading: false, error: '' });
      } catch (error) {
        if (error instanceof Error && error.name === 'StaleReply') return;
        if (current) setResult({ reports: [], loading: false, error: errorMessage(error) });
      }
    }
    load();
    return () => { current = false; };
  }, [callTool, kind, revision]);

  function rememberButton(event: SyntheticEvent<HTMLButtonElement>) {
    selectedButton.current = event.currentTarget;
  }

  let status = result.error;
  if (result.loading) {
    status = 'Reading reports…';
  } else if (!result.error) {
    if (!result.reports.length) status = 'No reports of this kind.';
    else if (!visible.length) status = 'No reports match your filter.';
    else if (result.reports.length === REPORT_LIMIT) status = `Newest ${REPORT_LIMIT} reports`;
    else status = `${visible.length} ${visible.length === 1 ? 'report' : 'reports'}`;
  }

  return (
    <>
      <div className="flex flex-1 flex-col gap-2 min-h-0" hidden={Boolean(selected)}>
        <div className="inspector-bar flex flex-none items-center gap-1.5">
          <MacFilterField
            value={filter}
            placeholder="Filter"
            ariaLabel="Filter reports"
            onChange={setFilter}
            accessory={(
              <MacSelect
                variant="popup"
                ariaLabel="Report kind"
                value={kind}
                options={KIND_OPTIONS}
                onValueChange={setKind}
              />
            )}
          />
        </div>

        {visible.length > 0 && (
          <div className="mac-card flex flex-[0_1_auto] flex-col min-h-0 overflow-hidden">
            <ul className="flex-1 min-h-0 m-0 p-1 overflow-y-auto thin-scroll list-none divide-y divide-separator" aria-label="Diagnostic reports">
              {visible.map((report) => {
                const row = (
                  <button
                    className="group flex items-center gap-2 w-full min-h-[44px] px-2 py-1.5 rounded-[8px] border-0 bg-transparent text-left hover:bg-hover active:bg-pressed transition-colors"
                    type="button"
                    title={report.name}
                    onContextMenuCapture={rememberButton}
                    onTouchStartCapture={rememberButton}
                    onClick={(event) => {
                      rememberButton(event);
                      setSelected(report);
                    }}
                  >
                    <span className="flex-none text-secondary">
                      {report.kind === 'crash' || report.kind === 'hang'
                        ? <AlertTriangle className="w-3.5 h-3.5 text-warning" strokeWidth={1.9} aria-hidden />
                        : <FileText className="w-3.5 h-3.5" strokeWidth={1.8} aria-hidden />}
                    </span>
                    <span className="flex flex-1 flex-col gap-0.5 min-w-0">
                      <span className="text-[12px] font-medium text-primary truncate leading-tight">
                        {report.process || report.name}
                      </span>
                      <span className="text-[10.5px] font-mono text-secondary truncate leading-tight">
                        {report.name}
                      </span>
                    </span>
                    <span className={`px-1.5 py-0.5 rounded-[5px] text-[10px] font-medium flex-none ${kindBadgeClasses(report.kind)}`}>
                      {KIND_LABELS[report.kind ?? ''] ?? 'Report'}
                    </span>
                    <ChevronRight className="w-3.5 h-3.5 flex-none text-tertiary group-hover:text-secondary transition-colors" strokeWidth={2} aria-hidden />
                  </button>
                );
                return (
                  <li key={report.id}>
                    <MacContextMenu trigger={row}>
                      <MacMenuItem label="Open" onClick={() => setSelected(report)} />
                      <MacMenuItem label="Save As…" disabled={saving} onClick={() => void saveReport(report)} />
                    </MacContextMenu>
                  </li>
                );
              })}
            </ul>
          </div>
        )}

        <footer className="inspector-footer flex flex-none items-center gap-2 min-h-[36px] mt-auto -mx-3 pl-3.5 pr-2 py-1 border-t border-separator">
          <span className="inspector-status flex-1 min-w-0 text-[11px] text-secondary break-words" role="status">
            {saving ? 'Saving…' : saveNote || status}
          </span>
          <MacTooltip label="Refresh Reports" side="top">
            <button
              className="grid place-items-center flex-none w-7 h-7 rounded-full border-0 bg-transparent text-secondary hover:text-primary hover:bg-hover active:bg-pressed disabled:opacity-40 transition-colors"
              type="button"
              aria-label="Refresh Reports"
              disabled={result.loading}
              onClick={() => setRevision((value) => value + 1)}
            >
              <Icon name="refresh" className={`icon w-3.5 h-3.5 ${result.loading ? 'animate-spin' : ''}`} />
            </button>
          </MacTooltip>
        </footer>
      </div>

      {selected && (
        <ReportDetail
          key={selected.id}
          report={selected}
          callTool={callTool}
          onBack={() => {
            setSelected(null);
            requestAnimationFrame(() => selectedButton.current?.focus());
          }}
        />
      )}
    </>
  );
}

function useReportSave(callTool: CallTool) {
  const [saving, setSaving] = useState(false);
  const [saveNote, setSaveNote] = useState('');

  useEffect(() => {
    if (!saveNote) return;
    const timer = setTimeout(() => setSaveNote(''), 6000);
    return () => clearTimeout(timer);
  }, [saveNote]);

  // Save As…: the original report, as the Mac saves the file, written by this browser. The host
  // sends at most 64 KB of it, so a longer report is saved cut and the note says so.
  async function saveReport(report: Report, detail?: ReturnType<typeof parseReport> | null) {
    setSaving(true);
    setSaveNote('');
    try {
      const original = detail?.original != null
        ? detail
        : parseReport(await callTool('read_crash_report', { id: report.id, format: 'json', raw: true }));
      if (original.original == null) throw new Error('Tether sent no original report.');
      saveBlob(new Blob([original.original], { type: 'text/plain' }), safeFileName(report.name, 'Report.txt'));
      if (original.originalTruncated) setSaveNote('Saved the first 64 KB of the report.');
    } catch (failure) {
      if (failure instanceof Error && failure.name === 'StaleReply') return;
      setSaveNote(`Not saved. ${errorMessage(failure)}`);
    } finally {
      setSaving(false);
    }
  }
  return { saving, saveNote, saveReport };
}

function ReportDetail({ report, callTool, onBack }: { report: Report; callTool: CallTool; onBack: () => void }) {
  const [detail, setDetail] = useState<ReturnType<typeof parseReport> | null>(null);
  const [error, setError] = useState('');
  const [showOriginal, setShowOriginal] = useState(false);
  const [copied, setCopied] = useState(false);
  const [copyError, setCopyError] = useState('');
  const { saving, saveNote, saveReport } = useReportSave(callTool);
  const date = report.date ? new Date(report.date) : null;
  const needsOriginal = showOriginal && detail?.original == null;

  async function copyReportText() {
    const content = showOriginal && detail?.original ? detail.original : detail?.summary;
    if (!content) return;
    const ok = await copyText(content);
    setCopyError(ok ? '' : 'Couldn’t copy the report to the clipboard.');
    setCopied(ok);
    if (ok) setTimeout(() => setCopied(false), 1600);
  }

  useEffect(() => {
    let current = true;
    async function load() {
      try {
        const value = parseReport(await callTool('read_crash_report', {
          id: report.id, format: 'json', raw: showOriginal,
        }));
        if (showOriginal && value.original === null) throw new Error('Tether sent no original report.');
        if (current) setDetail(value);
      } catch (failure) {
        if (failure instanceof Error && failure.name === 'StaleReply') return;
        if (current) setError(errorMessage(failure));
      }
    }
    load();
    return () => { current = false; };
  }, [callTool, report.id, showOriginal]);

  return (
    <section className="flex flex-1 flex-col gap-2 min-h-0 pb-2" aria-label="Report detail">
      <div className="flex flex-none items-center justify-between gap-2">
        <button className="push-button small" type="button" autoFocus onClick={onBack}>
          <ArrowLeft className="w-3 h-3" strokeWidth={2} aria-hidden />
          Reports
        </button>
        <div className="flex items-center gap-1.5">
          {detail && (
            <MacTooltip label={copied ? 'Copied' : 'Copy Report'}>
              <button
                className="push-button small px-2"
                type="button"
                aria-label="Copy report"
                onClick={copyReportText}
              >
                {copied
                  ? <Check className="w-3 h-3 text-success" strokeWidth={2.2} aria-hidden />
                  : <Copy className="w-3 h-3" strokeWidth={1.85} aria-hidden />}
              </button>
            </MacTooltip>
          )}
          {detail && (
            <MacTooltip label="Save As…">
              <button
                className="push-button small px-2"
                type="button"
                aria-label="Save As…"
                disabled={saving}
                onClick={() => void saveReport(report, detail)}
              >
                <Download className="w-3 h-3" strokeWidth={1.9} aria-hidden />
              </button>
            </MacTooltip>
          )}
          {detail && !showOriginal && (
            <button
              className="push-button small"
              type="button"
              onClick={() => {
                setError('');
                setCopyError('');
                setCopied(false);
                setShowOriginal(true);
              }}
            >
              Show Original
            </button>
          )}
        </div>
      </div>

      <header className="px-0.5 break-words">
        <h3 className="text-[12px] font-semibold text-primary leading-snug">{report.name}</h3>
        {date && !Number.isNaN(date.getTime()) && (
          <time className="text-[11px] text-secondary" dateTime={report.date}>
            {dateFormat.format(date)}
          </time>
        )}
      </header>

      <div className="mac-card flex-1 min-h-0 p-2.5 overflow-auto thin-scroll select-text" tabIndex={0}>
        {detail && (
          <pre className="m-0 mb-2 font-mono text-[11px] leading-relaxed text-primary whitespace-pre-wrap break-words">
            {detail.summary || 'Tether cannot summarise this report.'}
          </pre>
        )}
        {showOriginal && detail?.original != null && (
          <>
            <h4 className="mt-2 mb-1 pt-2 border-t border-separator text-[11px] font-semibold text-secondary">
              Original Report
            </h4>
            <pre className="m-0 mb-2 font-mono text-[10.5px] leading-relaxed text-secondary whitespace-pre-wrap break-words">
              {detail.original}
            </pre>
            {detail.originalTruncated && (
              <p className="text-[11px] text-tertiary">The original report was cut at 64 KB.</p>
            )}
          </>
        )}
        {copyError && <p className="text-[11px] text-error" role="alert">{copyError}</p>}
        {saveNote && <p className="text-[11px] text-secondary" role="status">{saveNote}</p>}
        {error
          ? <p className="text-[11.5px] text-error" role="alert">{error}</p>
          : (!detail || needsOriginal) && (
            <p className="text-[11.5px] text-secondary" role="status">Reading report…</p>
          )}
      </div>
    </section>
  );
}
