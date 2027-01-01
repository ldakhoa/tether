// The Accessibility inspector tab, matching Tether Mac's AccessibilityTab: an audit of labels,
// touch targets, contrast, images, duplicate labels and largest text size with live issue
// highlights on the mirrored screen, and the screen-reader navigator (ReadingOrder.tsx).

import { browserPreview } from '../lib/browserPreview.ts';
import { AlertCircle, AlertTriangle, Check, CheckCircle2, Contrast, Copy, Info, Loader2, Scan, Type } from 'lucide-react';
import { useEffect, useMemo, useState } from 'react';
import { screenChanged } from '../lib/screenCheck.ts';
import { parseAuditReport, parseTree } from '../lib/tools.ts';
import { errorMessage } from '../types.ts';
import type {
  AccessibilityAuditIssue,
  AccessibilityAuditReport,
  AccessibilitySeverity,
  CallTool,
  ElementHighlight,
  ElementTree,
  Point,
  Size,
} from '../types.ts';
import { MacSection, MacSegmentedControl } from '../ui/MacControls.tsx';
import { MacSwitch } from '../ui/MacSwitch.tsx';
import { GlassControls } from '../ui/WindowGlass.tsx';
import { MacTooltip } from '../ui/MacTooltip.tsx';
import { ElementControls } from './ElementControls.tsx';
import { ReadingOrder } from './ReadingOrder.tsx';

interface AccessibilityTabProps {
  callTool: CallTool;
  toolNames: ReadonlySet<string>;
  fallbackScreen: Size | null;
  /** Names the navigator TalkBack. */
  android: boolean;
  onTap: (point: Point, treeScreen: Size) => boolean;
  onHighlightChange: (highlight: ElementHighlight | null) => void;
}

/** How long between looks at the screen while an issue is outlined on it. */
const SCREEN_CHECK_MS = 2000;

const SEVERITIES: readonly {
  key: AccessibilitySeverity;
  title: string;
  singular: string;
  badgeClass: string;
  dotClass: string;
}[] = [
  {
    key: 'error',
    title: 'Errors',
    singular: 'error',
    badgeClass: 'bg-error/14 text-error',
    dotClass: 'text-error',
  },
  {
    key: 'warning',
    title: 'Warnings',
    singular: 'warning',
    badgeClass: 'bg-warning/14 text-warning',
    dotClass: 'text-warning',
  },
  {
    key: 'notice',
    title: 'Notices',
    singular: 'notice',
    badgeClass: 'bg-accent/14 text-accent-text',
    dotClass: 'text-accent-text',
  },
];

function SeverityIcon({ severity }: { severity: AccessibilitySeverity }) {
  if (severity === 'error') return <AlertCircle className="w-3.5 h-3.5 text-error flex-none" strokeWidth={2} aria-hidden />;
  if (severity === 'warning') return <AlertTriangle className="w-3.5 h-3.5 text-warning flex-none" strokeWidth={2} aria-hidden />;
  return <Info className="w-3.5 h-3.5 text-accent-text flex-none" strokeWidth={2} aria-hidden />;
}

function summarizeReport(report: AccessibilityAuditReport): string {
  if (!report.issues.length) return `No issues in ${report.elementsChecked} elements`;
  const parts = SEVERITIES.map(({ key, title, singular }) => {
    const count = report.issues.filter((issue) => issue.severity === key).length;
    if (!count) return null;
    return `${count} ${count === 1 ? singular : title.toLowerCase()}`;
  }).filter(Boolean);
  return parts.join(', ');
}

export function AccessibilityTab({ callTool, toolNames, fallbackScreen, android, onTap, onHighlightChange }: AccessibilityTabProps) {
  const [section, setSection] = useState<'audit' | 'reader' | 'elements'>('audit');
  // The navigator is made when first asked for, and kept so it holds its place.
  const [readerOpened, setReaderOpened] = useState(false);
  const reader = browserPreview ? 'Reading Order' : android ? 'TalkBack' : 'VoiceOver';
  const [checksLargestText, setChecksLargestText] = useState(false);
  const [checksContrast, setChecksContrast] = useState(true);
  const [auditing, setAuditing] = useState(false);
  const [report, setReport] = useState<AccessibilityAuditReport | null>(null);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [showsAll, setShowsAll] = useState(false);
  const [copied, setCopied] = useState(false);
  const [error, setError] = useState('');
  // The elements as the audit left them, and whether the device has since moved to another screen.
  const [audited, setAudited] = useState<ElementTree | null>(null);
  const [moved, setMoved] = useState(false);

  const treeScreen = report?.screen ?? fallbackScreen;
  const outlined = useMemo(() => {
    if (!report) return [];
    const issues = showsAll ? report.issues : report.issues.filter((issue) => issue.id === selectedId);
    return issues.flatMap((issue) => issue.elements.map((element) => element.frame))
      .filter((frame) => frame.width > 0 && frame.height > 0);
  }, [report, selectedId, showsAll]);

  // While something is outlined, look now and then at whether its screen is still the one shown.
  useEffect(() => {
    if (section !== 'audit' || !audited || !outlined.length) return;
    let current = true;
    let timer: ReturnType<typeof setTimeout>;
    const check = async () => {
      try {
        const now = parseTree(await callTool('describe_ui', { format: 'json' }));
        if (current) setMoved(screenChanged(audited, now, outlined));
      } catch {
        // A read that fails says nothing about the screen.
      }
      if (current) timer = setTimeout(check, SCREEN_CHECK_MS);
    };
    timer = setTimeout(check, SCREEN_CHECK_MS);
    return () => {
      current = false;
      clearTimeout(timer);
    };
  }, [section, audited, outlined, callTool]);

  // Clear highlight on unmount.
  useEffect(() => () => onHighlightChange(null), [onHighlightChange]);

  // Publish the outlines onto the mirrored canvas, unless their screen has gone.
  useEffect(() => {
    // The navigator outlines its own element.
    if (section !== 'audit') return;
    if (!report || !treeScreen || moved || !outlined.length) {
      onHighlightChange(null);
      return;
    }
    const chosen = showsAll ? report.issues[0] : report.issues.find((issue) => issue.id === selectedId);
    onHighlightChange({
      frame: outlined[0],
      treeScreen,
      isHover: false,
      severity: chosen?.severity,
      extraFrames: outlined.slice(1),
    });
  }, [section, report, treeScreen, selectedId, showsAll, moved, outlined, onHighlightChange]);

  const grouped = useMemo(() => {
    if (!report) return [];
    return SEVERITIES
      .map((meta) => ({
        ...meta,
        issues: report.issues.filter((issue) => issue.severity === meta.key),
      }))
      .filter((group) => group.issues.length > 0);
  }, [report]);

  async function runAudit() {
    setAuditing(true);
    setError('');
    try {
      const result = await callTool('accessibility_audit', {
        format: 'json',
        contrast: checksContrast,
        largest_text: checksLargestText,
      });
      const parsed = parseAuditReport(result);
      const tree = await callTool('describe_ui', { format: 'json' }).then(parseTree).catch(() => null);
      setAudited(tree);
      setMoved(false);
      setReport(parsed);
      setSelectedId(parsed.issues[0]?.id ?? null);
    } catch (failure) {
      if (failure instanceof Error && failure.name === 'StaleReply') return;
      setError(errorMessage(failure));
    } finally {
      setAuditing(false);
    }
  }

  function copyReport() {
    if (!report?.text) return;
    navigator.clipboard?.writeText(report.text).then(() => {
      setCopied(true);
      setTimeout(() => setCopied(false), 1600);
    }).catch(() => {});
  }

  return (
    <div className="flex flex-1 flex-col gap-3 min-h-0 overflow-y-auto thin-scroll pb-3">
      <GlassControls className="contents">
        <MacSegmentedControl
          ariaLabel="Section"
          value={section}
          options={[{ value: 'audit', label: 'Audit' }, { value: 'reader', label: reader },
            ...(toolNames.has('assert_ui') ? [{ value: 'elements' as const, label: 'Elements' }] : [])]}
          onChange={(next) => {
            if (next === 'reader') {
              setReaderOpened(true);
              onHighlightChange(null);
            }
            if (next === 'elements') onHighlightChange(null);
            setSection(next);
          }}
        />
        {section === 'audit' && (
          <section className="mac-card px-2.5 divide-y divide-separator" aria-label="Audit options">
            {!browserPreview && (
              <div className="flex items-center justify-between gap-2 min-h-[36px] py-1">
                <MacTooltip label="Temporarily switches to the largest accessibility text size, audits, and restores it">
                  <span className="inline-flex items-center gap-2 text-[12px] text-primary" data-lg-ignore="">
                    <Type className="w-[15px] h-[15px] text-secondary" strokeWidth={1.75} aria-hidden />
                    Largest Text Size
                  </span>
                </MacTooltip>
                <MacSwitch
                  ariaLabel="Check with largest text size"
                  checked={checksLargestText}
                  disabled={auditing}
                  onCheckedChange={setChecksLargestText}
                />
              </div>
            )}

            <div className="flex items-center justify-between gap-2 min-h-[36px] py-1">
              <span className="inline-flex items-center gap-2 text-[12px] text-primary" data-lg-ignore="">
                <Contrast className="w-[15px] h-[15px] text-secondary" strokeWidth={1.75} aria-hidden />
                Check Contrast
              </span>
              <MacSwitch
                ariaLabel="Estimate text contrast"
                checked={checksContrast}
                disabled={auditing}
                onCheckedChange={setChecksContrast}
              />
            </div>

            <div className="py-2.5" data-lg-ignore="">
              <button
                type="button"
                className="push-button primary w-full h-[28px]"
                disabled={auditing}
                onClick={() => void runAudit()}
              >
                {auditing ? (
                  <>
                    <Loader2 className="w-3.5 h-3.5 animate-spin" aria-hidden />
                    Auditing…
                  </>
                ) : (
                  'Run Audit'
                )}
              </button>
            </div>
          </section>
        )}
      </GlassControls>

      {section === 'elements' && <ElementControls callTool={callTool} toolNames={toolNames} />}

      {readerOpened && (
        <ReadingOrder
          active={section === 'reader'}
          reader={reader}
          callTool={callTool}
          onTap={onTap}
          onHighlightChange={onHighlightChange}
        />
      )}

      {section === 'audit' && (
        <>
          {error && (
            <p className="px-2.5 py-1.5 rounded-[8px] bg-error/12 border border-error/25 text-[11.5px] text-error break-words" role="alert">
              {error}
            </p>
          )}

          {!report && !auditing && (
            <p className="px-1 text-[11.5px] leading-relaxed text-secondary">
              Checks the screen the device shows now: labels, touch targets, text contrast, images and repeated labels.
            </p>
          )}

          {report && moved && outlined.length > 0 && (
            <p id="audit-moved" className="px-1 text-[11.5px] leading-relaxed text-secondary" role="status">
              The screen has changed since this audit, so its issues are not outlined. Run it again.
            </p>
          )}

          {report && (
            <>
              <section className="mac-card px-2.5 divide-y divide-separator" aria-label="Audit summary">
                <div className="flex items-center justify-between gap-2 min-h-[36px] py-1.5">
                  <span className="inline-flex items-center gap-2 text-[12px] font-medium text-primary min-w-0">
                    {report.issues.length === 0
                      ? <CheckCircle2 className="w-4 h-4 text-success flex-none" strokeWidth={1.9} aria-hidden />
                      : <AlertTriangle className="w-4 h-4 text-warning flex-none" strokeWidth={1.9} aria-hidden />}
                    <span className="truncate">{summarizeReport(report)}</span>
                  </span>
                  {report.text && (
                    <MacTooltip label={copied ? 'Copied' : 'Copy Report as Text'}>
                      <button
                        type="button"
                        aria-label="Copy report"
                        onClick={copyReport}
                        className="grid place-items-center flex-none w-6 h-6 rounded-[6px] text-secondary hover:text-primary hover:bg-hover transition-colors"
                      >
                        {copied
                          ? <Check className="w-3.5 h-3.5 text-success" strokeWidth={2.2} aria-hidden />
                          : <Copy className="w-3.5 h-3.5" strokeWidth={1.8} aria-hidden />}
                      </button>
                    </MacTooltip>
                  )}
                </div>

                <div className="flex items-center justify-between gap-2 min-h-[36px] py-1">
                  <span className="inline-flex items-center gap-2 text-[12px] text-primary">
                    <Scan className="w-[15px] h-[15px] text-secondary" strokeWidth={1.75} aria-hidden />
                    Show All on Canvas
                  </span>
                  <MacSwitch
                    ariaLabel="Show all issues on canvas"
                    checked={showsAll}
                    disabled={report.issues.length === 0}
                    onCheckedChange={setShowsAll}
                  />
                </div>
              </section>

              {grouped.map((group) => (
                <MacSection key={group.key} title={`${group.title} (${group.issues.length})`}>
                  <ul className="m-0 p-1 list-none divide-y divide-separator">
                    {group.issues.map((issue) => (
                      <IssueRow
                        key={issue.id}
                        issue={issue}
                        selected={issue.id === selectedId}
                        onSelect={() => {
                          setShowsAll(false);
                          setSelectedId((prev) => (prev === issue.id ? null : issue.id));
                        }}
                      />
                    ))}
                  </ul>
                </MacSection>
              ))}

              {report.notes.length > 0 && (
                <div className="flex flex-col gap-1 px-1 text-[10.5px] leading-relaxed text-tertiary">
                  {report.notes.map((note, idx) => (
                    <p key={idx}>{note}</p>
                  ))}
                </div>
              )}
            </>
          )}
        </>
      )}
    </div>
  );
}

function IssueRow({
  issue,
  selected,
  onSelect,
}: {
  issue: AccessibilityAuditIssue;
  selected: boolean;
  onSelect: () => void;
}) {
  const first = issue.elements[0];
  const targetLabel = first
    ? [first.role, first.label ? `“${first.label}”` : first.identifier ? `#${first.identifier}` : null]
      .filter(Boolean)
      .join(' ')
    : '';

  return (
    <li>
      <button
        type="button"
        onClick={onSelect}
        aria-expanded={selected}
        className={`flex flex-col gap-1 w-full px-2 py-2 rounded-[8px] border-0 text-left transition-colors ${
          selected ? 'bg-selection' : 'bg-transparent hover:bg-hover'
        }`}
      >
        <div className="flex items-start gap-2">
          <span className="mt-0.5">
            <SeverityIcon severity={issue.severity} />
          </span>
          <div className="flex-1 min-w-0">
            <p className="text-[12px] font-medium text-primary leading-snug">{issue.title}</p>
            {targetLabel && (
              <p className="text-[11px] font-mono text-secondary truncate mt-0.5">{targetLabel}</p>
            )}
          </div>
        </div>

        {selected && (
          <div className="mt-1.5 pl-5.5 flex flex-col gap-1.5 text-[11px] leading-relaxed">
            {issue.detail && (
              <p className="font-mono text-[10.5px] text-secondary">{issue.detail}</p>
            )}
            {issue.why && (
              <p className="text-secondary">{issue.why}</p>
            )}
            {issue.fix && (
              <p className="text-primary">
                <span className="font-semibold text-accent-text">Fix: </span>
                {issue.fix}
              </p>
            )}
          </div>
        )}
      </button>
    </li>
  );
}
