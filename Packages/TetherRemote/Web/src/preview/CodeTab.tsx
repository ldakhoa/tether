// Where the app's source has a view that was chosen on the screen, and the views around it.
import { useEffect, useRef, useState, useSyncExternalStore } from 'react';
import { copyText } from '../lib/saving.ts';
import { parseJSON } from '../lib/tools.ts';
import { hoverQueue } from '../lib/webPicker.ts';
import { errorMessage, type CallTool, type ElementHighlight, type Point, type Size, type StagePicker } from '../types.ts';
import type { CodeView } from './appScreen.ts';
import { afterEdit, pick, picked as lastPicked } from './code.ts';
import { editNews, onEditNews } from './edits.ts';

const placeOf = ({ file, line }: CodeView) => file + ':' + line;

export default function CodeTab({ deviceId, callTool, screen, onHighlightChange, onStagePicker }: {
  deviceId: string; callTool: CallTool; screen: Size | null;
  onHighlightChange: (highlight: ElementHighlight | null) => void;
  /** Takes the screen for choosing a view, or gives it back (null). */
  onStagePicker: (picker: StagePicker | null) => void;
}) {
  const { version } = useSyncExternalStore(onEditNews, editNews);
  const [picked, setPicked] = useState(() => lastPicked?.deviceId === deviceId ? lastPicked : null);
  const [picking, setPicking] = useState(false);
  const [hovered, setHovered] = useState<CodeView | null>(null);
  const [status, setStatus] = useState('');
  const selected = picked?.views[picked.index];

  useEffect(() => { pick(picked); }, [picked]);

  const read = useRef(async (point: Point) =>
    parseJSON<{ views: CodeView[] }>(await callTool('view_code', { ...point }), 'code').views).current;

  useEffect(() => {
    if (!picked || picked.version === version) return;
    let current = true;
    read(picked.point).then(views => {
      if (!current) return;
      const same = afterEdit(picked, views, version);
      setPicked(same);
      if (!same) setStatus('After the edit, the view is not in its place any more. Select it again.');
    }).catch(() => { /* The app stopped with this edit. The next one may mend it. */ });
    return () => { current = false; };
  }, [version, picked, read]);

  const outlined = hovered ?? (picking ? null : selected);
  useEffect(() => {
    onHighlightChange(outlined && screen ? { frame: outlined.frame, treeScreen: screen, isHover: Boolean(hovered) } : null);
    return () => onHighlightChange(null);
  }, [outlined, hovered, screen, onHighlightChange]);

  // Until a view is chosen the screen belongs to this tab, and nothing reaches the app.
  const width = screen?.width ?? 0, height = screen?.height ?? 0;
  useEffect(() => {
    if (!picking || !width || !height) return undefined;
    const queue = hoverQueue(async point => (await read(point))[0], (found, failure) => {
      setHovered(found ?? null);
      setStatus(failure ? errorMessage(failure) : found ? placeOf(found) : '');
    });
    onStagePicker({
      screen: { width, height },
      move: queue.move,
      pick: point => {
        read(point).then(views => {
          if (!views.length) return setStatus('None of the app’s own views is there.');
          setPicked({ deviceId, point, version, views, index: 0 });
          setPicking(false);
          setStatus('');
        }).catch(error => setStatus(errorMessage(error)));
      },
    });
    const stop = (event: KeyboardEvent) => {
      if (event.key !== 'Escape') return;
      event.preventDefault();
      event.stopPropagation();
      setPicking(false);
    };
    document.addEventListener('keydown', stop, { capture: true });
    return () => {
      queue.stop();
      document.removeEventListener('keydown', stop, { capture: true });
      onStagePicker(null);
      setHovered(null);
      setStatus('');
    };
  }, [picking, width, height, deviceId, version, read, onStagePicker]);

  async function copy(view: CodeView) {
    setStatus(await copyText(`${view.name} in ${placeOf(view)}`) ? 'Copied.' : 'Couldn’t copy to the clipboard.');
  }

  return (
    <>
      <div className="inspector-bar flex flex-none items-center">
        <button type="button" className="push-button small" aria-pressed={picking} disabled={!screen}
          onClick={() => setPicking(!picking)}>Select View</button>
      </div>
      <div className="preview-scroll thin-scroll">
        {picked ? (
          <ul className="code-views" aria-label="Views at this point" onPointerLeave={() => setHovered(null)}>
            {picked.views.map((view, index) => (
              <li key={index}>
                <button type="button" aria-pressed={index === picked.index} onClick={() => setPicked({ ...picked, index })}
                  onPointerEnter={event => { if (event.pointerType === 'mouse' && !picking) setHovered(view); }}>
                  <span>{view.name}</span>
                  <code title={placeOf(view)}>{placeOf(view)}</code>
                </button>
              </li>
            ))}
          </ul>
        ) : (
          <p className="px-1 py-3 text-[12px] text-secondary">
            {picking ? 'Choose a view on the screen. Nothing reaches the app until you do, or choose Select View again.'
              : 'Choose Select View, and then a view on the screen, to see the line of code that made it.'}
          </p>
        )}
      </div>
      <footer className="inspector-footer flex flex-none items-center gap-2 min-h-[36px] mt-auto -mx-3 pl-3.5 pr-2 py-1 border-t border-separator">
        <span className="inspector-status flex-1 min-w-0 text-[11px] text-secondary break-words" role="status">{status}</span>
        <button type="button" className="push-button small" disabled={!selected || picked?.version !== version} onClick={() => void copy(selected!)}>Copy for Agent</button>
      </footer>
    </>
  );
}
