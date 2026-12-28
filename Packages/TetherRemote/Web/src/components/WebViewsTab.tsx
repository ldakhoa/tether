import { useCallback, useEffect, useRef, useState } from 'react';
import { filterWebConsole, parseWebElementFrame, parseWebViews } from '../lib/simulatorTools.ts';
import { replyText } from '../lib/tools.ts';
import { errorMessage } from '../types.ts';
import type { CallTool, ElementHighlight, Rect, Size, StagePicker } from '../types.ts';
import { hoverQueue, parsePickedElement } from '../lib/webPicker.ts';
import { MacSelect } from '../ui/MacSelect.tsx';
import { forPeople } from '../lib/wording.ts';

const CONSOLE_LEVELS = [
  { value: '', label: 'All Levels' },
  { value: 'log', label: 'Log' },
  { value: 'debug', label: 'Debug' },
  { value: 'info', label: 'Info' },
  { value: 'warning', label: 'Warning' },
  { value: 'error', label: 'Error' },
];

interface WebViewsTabProps {
  callTool: CallTool;
  toolNames: ReadonlySet<string>;
  screen: Size | null;
  onHighlightChange: (highlight: ElementHighlight | null) => void;
  /** Takes the mirrored screen for picking an element, or gives it back (null). */
  onStagePicker: (picker: StagePicker | null) => void;
}

export function WebViewsTab({ callTool, toolNames, screen, onHighlightChange, onStagePicker }: WebViewsTabProps) {
  const [pages, setPages] = useState<ReturnType<typeof parseWebViews>>([]);
  const [page, setPage] = useState('');
  const [selector, setSelector] = useState('');
  const [level, setLevel] = useState('');
  const [output, setOutput] = useState('');
  const [consoleShown, setConsoleShown] = useState(false);
  const [frame, setFrame] = useState<Rect | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const [picking, setPicking] = useState(false);
  const [hovered, setHovered] = useState<Rect | null>(null);
  const [pickNote, setPickNote] = useState('');
  const generation = useRef(0);

  const run = useCallback(async (tool: string, args: Record<string, unknown> = {}) => {
    const current = ++generation.current;
    setBusy(true);
    setError('');
    setOutput('');
    setFrame(null);
    setConsoleShown(tool === 'get_webview_console');
    try {
      const text = replyText(await callTool(tool, args), 'WebKit reply');
      if (current !== generation.current) return;
      if (tool === 'list_webviews') {
        const next = parseWebViews(text);
        setPages(next);
        setPage((selected) => next.some((item) => item.id === selected) ? selected : next[0]?.id ?? '');
        if (!next.length) setOutput(forPeople(text));
      } else {
        // Markup is the page's own text; everything else may tell an agent what to call next.
        setOutput(tool === 'get_webview_html' ? text : forPeople(text));
        if (tool === 'inspect_webview_element') {
          setFrame(parseWebElementFrame(text));
          // Picked by pointing: its selector goes in the field, ready for Read HTML.
          if ('x' in args) setSelector(parsePickedElement(text).selector);
        }
      }
    } catch (failure) {
      if (current === generation.current) setError(errorMessage(failure));
    } finally {
      if (current === generation.current) setBusy(false);
    }
  }, [callTool]);

  useEffect(() => {
    void run('list_webviews');
    return () => { generation.current += 1; };
  }, [run]);

  useEffect(() => {
    const shown = picking ? hovered : frame;
    onHighlightChange(shown && screen ? { frame: shown, treeScreen: screen, isHover: picking } : null);
    return () => onHighlightChange(null);
  }, [picking, hovered, frame, screen, onHighlightChange]);

  // While picking, the mirrored screen belongs to this tab: pointing outlines the element under
  // the pointer, a click chooses it, and nothing reaches the device.
  const screenWidth = screen?.width ?? 0;
  const screenHeight = screen?.height ?? 0;
  useEffect(() => {
    if (!picking || !page || !screenWidth || !screenHeight) return undefined;
    const queue = hoverQueue(
      async (point) => parsePickedElement(replyText(
        await callTool('inspect_webview_element', { page, x: point.x, y: point.y }), 'WebKit reply')),
      (found, failure) => {
        setHovered(found?.frame ?? null);
        setPickNote(failure ? forPeople(errorMessage(failure)) : '');
      },
    );
    onStagePicker({
      screen: { width: screenWidth, height: screenHeight },
      move: queue.move,
      pick: (point) => {
        setPicking(false);
        void run('inspect_webview_element', { page, x: Math.round(point.x), y: Math.round(point.y) });
      },
    });
    const onKeyDown = (event: globalThis.KeyboardEvent) => {
      if (event.key !== 'Escape') return;
      event.preventDefault();
      event.stopPropagation();
      setPicking(false);
    };
    document.addEventListener('keydown', onKeyDown, { capture: true });
    return () => {
      queue.stop();
      document.removeEventListener('keydown', onKeyDown, { capture: true });
      onStagePicker(null);
      setHovered(null);
      setPickNote('');
    };
  }, [picking, page, screenWidth, screenHeight, callTool, run, onStagePicker]);

  const trimmedSelector = selector.trim();
  const shownOutput = consoleShown ? filterWebConsole(output, level) : output;
  return (
    <div className="flex flex-1 min-h-0 flex-col gap-2 overflow-y-auto thin-scroll pb-3">
      <button type="button" className="push-button small" disabled={busy} onClick={() => void run('list_webviews')}>
        Refresh Web Views
      </button>
      {pages.length > 0 && (
        <div className="flex items-center justify-between gap-2 text-[12px]">
          <label htmlFor="webview-page">Page</label>
          <div className="min-w-0">
            <MacSelect
              id="webview-page"
              ariaLabel="Page"
              variant="popup"
              value={page}
              disabled={busy}
              options={pages.map(({ id, label }) => ({ value: id, label }))}
              onValueChange={next => {
                setPicking(false);
                setPage(next);
                setOutput('');
                setFrame(null);
              }}
            />
          </div>
        </div>
      )}
      {page && toolNames.has('get_webview_console') && (
        <>
          <div className="flex items-center justify-between gap-2 text-[12px]">
            <label htmlFor="webview-level">Console Level</label>
            <MacSelect
              id="webview-level"
              ariaLabel="Console Level"
              variant="popup"
              value={level}
              options={CONSOLE_LEVELS}
              onValueChange={setLevel}
            />
          </div>
          <button type="button" className="push-button small" disabled={busy}
            onClick={() => void run('get_webview_console', { page, limit: 100 })}>Read Console</button>
        </>
      )}
      {page && (toolNames.has('get_webview_html') || toolNames.has('inspect_webview_element')) && (
        <label className="flex flex-col gap-1 text-[11px] text-secondary">
          CSS Selector
          <input type="text" className="mac-input" value={selector} spellCheck={false}
            placeholder="Optional for HTML" onChange={(event) => setSelector(event.target.value)} />
        </label>
      )}
      {page && (
        <div className="flex flex-wrap gap-2">
          {toolNames.has('get_webview_html') && (
            <button type="button" className="push-button small" disabled={busy}
              onClick={() => void run('get_webview_html', trimmedSelector ? { page, selector: trimmedSelector } : { page })}>
              Read HTML
            </button>
          )}
          {toolNames.has('inspect_webview_element') && (
            <button type="button" className="push-button small" disabled={busy || !trimmedSelector}
              onClick={() => void run('inspect_webview_element', { page, selector: trimmedSelector })}>
              Inspect Element
            </button>
          )}
          {toolNames.has('inspect_webview_element') && screen && (
            <button type="button" className="push-button small" disabled={busy} aria-pressed={picking}
              onClick={() => setPicking(!picking)}>
              Select Element
            </button>
          )}
        </div>
      )}
      {picking && (
        <p className="text-[11px] text-secondary break-words" role="status">
          {pickNote || 'Point at the mirrored screen and click an element. Nothing reaches the device; press Escape to stop.'}
        </p>
      )}
      {busy && <p className="text-[11px] text-secondary" role="status">Reading WebKit…</p>}
      {error && <p className="text-[11px] text-error break-words" role="alert">{error}</p>}
      {output && (
        <pre className="whitespace-pre-wrap break-words rounded-md border border-separator p-2 text-[11px]">
          {shownOutput || 'No messages at this level.'}
        </pre>
      )}
    </div>
  );
}
