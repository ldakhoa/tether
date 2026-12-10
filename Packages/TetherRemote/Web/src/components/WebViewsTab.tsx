import { useCallback, useEffect, useRef, useState } from 'react';
import { filterWebConsole, parseWebElementFrame, parseWebViews } from '../lib/simulatorTools.ts';
import { replyText } from '../lib/tools.ts';
import { errorMessage } from '../types.ts';
import type { CallTool, ElementHighlight, Rect, Size } from '../types.ts';
import { forPeople } from '../lib/wording.ts';

interface WebViewsTabProps {
  callTool: CallTool;
  toolNames: ReadonlySet<string>;
  screen: Size | null;
  onHighlightChange: (highlight: ElementHighlight | null) => void;
}

export function WebViewsTab({ callTool, toolNames, screen, onHighlightChange }: WebViewsTabProps) {
  const [pages, setPages] = useState<ReturnType<typeof parseWebViews>>([]);
  const [page, setPage] = useState('');
  const [selector, setSelector] = useState('');
  const [level, setLevel] = useState('');
  const [output, setOutput] = useState('');
  const [consoleShown, setConsoleShown] = useState(false);
  const [frame, setFrame] = useState<Rect | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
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
        if (tool === 'inspect_webview_element') setFrame(parseWebElementFrame(text));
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
    onHighlightChange(frame && screen ? { frame, treeScreen: screen, isHover: false } : null);
    return () => onHighlightChange(null);
  }, [frame, screen, onHighlightChange]);

  const trimmedSelector = selector.trim();
  const shownOutput = consoleShown ? filterWebConsole(output, level) : output;
  return (
    <div className="flex flex-1 min-h-0 flex-col gap-2 overflow-y-auto thin-scroll pb-3">
      <button type="button" className="push-button small" disabled={busy} onClick={() => void run('list_webviews')}>
        Refresh Web Views
      </button>
      {pages.length > 0 && (
        <label className="flex flex-col gap-1 text-[11px] text-secondary">
          Page
          <select className="mac-input w-full" value={page} disabled={busy} onChange={(event) => {
            setPage(event.target.value);
            setOutput('');
            setFrame(null);
          }}>
            {pages.map((item) => <option key={item.id} value={item.id}>{item.label}</option>)}
          </select>
        </label>
      )}
      {page && toolNames.has('get_webview_console') && (
        <div className="flex items-end gap-2">
          <label className="flex flex-1 flex-col gap-1 text-[11px] text-secondary">
            Console Level
            <select className="mac-input" value={level} onChange={(event) => setLevel(event.target.value)}>
              <option value="">All Levels</option>
              <option value="log">Log</option>
              <option value="debug">Debug</option>
              <option value="info">Info</option>
              <option value="warning">Warning</option>
              <option value="error">Error</option>
            </select>
          </label>
          <button type="button" className="push-button small" disabled={busy}
            onClick={() => void run('get_webview_console', { page, limit: 100 })}>Read Console</button>
        </div>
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
        </div>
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
