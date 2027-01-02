// The app's previews, each with a picture. Choosing one opens it on the device in the app's place.
import { useEffect, useMemo, useRef, useState, useSyncExternalStore } from 'react';
import { bytesToDataUrl } from '../lib/review.ts';
import { parseJSON, replyText } from '../lib/tools.ts';
import { MacFilterField } from '../ui/MacControls.tsx';
import { errorMessage, type CallTool } from '../types.ts';
import type { AppPreview, AppPreviews } from './appScreen.ts';
import { deviceChanges, onDeviceChange } from './changes.ts';
import { editNews, onEditNews } from './edits.ts';

export const titleOf = ({ name, file }: AppPreview) => name ?? file.replace(/\.swift$/, '');
const placeOf = ({ file, line }: AppPreview) => file + (line ? ':' + line : '');

/** Taken once it is scrolled to, and again after each edit. */
function usePicture(preview: AppPreview, version: number, callTool: CallTool) {
  const frame = useRef<HTMLSpanElement>(null);
  const [picture, setPicture] = useState({ image: '', problem: '' });
  useEffect(() => {
    let current = true;
    const observer = new IntersectionObserver(entries => {
      if (!entries.some(entry => entry.isIntersecting)) return;
      observer.disconnect();
      callTool('capture_preview', { id: preview.id }).then(result => {
        replyText(result, 'picture');
        const [image] = result.type === 'tool' ? result.images ?? [] : [];
        if (current && image) setPicture({ image: bytesToDataUrl(image.data, image.mimeType), problem: '' });
      }).catch(error => { if (current) setPicture({ image: '', problem: errorMessage(error) }); });
    });
    observer.observe(frame.current!);
    return () => { current = false; observer.disconnect(); };
  }, [preview.id, version, callTool]);
  return { frame, ...picture };
}

function PreviewCard({ preview, shown, disabled, version, callTool, open }: {
  preview: AppPreview; shown: boolean; disabled: boolean; version: number; callTool: CallTool; open: () => void;
}) {
  const { frame, image, problem } = usePicture(preview, version, callTool);
  return (
    <li>
      <button type="button" className="preview-card" aria-pressed={shown} disabled={disabled} onClick={open}>
        <span ref={frame} className="preview-picture">
          {image ? <img src={image} alt="" draggable={false} /> : problem}
        </span>
        <span className="preview-name">{titleOf(preview)}</span>
        <span className="preview-place">{placeOf(preview)}</span>
      </button>
    </li>
  );
}

export default function PreviewsTab({ callTool }: { callTool: CallTool }) {
  const { version } = useSyncExternalStore(onEditNews, editNews);
  const changes = useSyncExternalStore(onDeviceChange, deviceChanges);
  const [list, setList] = useState<AppPreviews | null>(null);
  const [filter, setFilter] = useState('');
  const [opening, setOpening] = useState(false);
  const [problem, setProblem] = useState('');
  const [unread, setUnread] = useState('');

  // An edit can mend a preview that stopped.
  useEffect(() => { setProblem(''); }, [version]);

  useEffect(() => {
    let current = true;
    callTool('list_previews').then(result => {
      if (!current) return;
      setList(parseJSON<AppPreviews>(result, 'list of previews'));
      setUnread('');
    }).catch(error => { if (current) setUnread(errorMessage(error)); });
    return () => { current = false; };
  }, [version, changes, callTool]);

  async function open(id: string) {
    setOpening(true);
    setProblem('');
    setList(before => before && { ...before, shown: id || undefined });
    try {
      replyText(await callTool('open_preview', { id }), 'answer');
    } catch (error) {
      setProblem(errorMessage(error));
    } finally {
      setOpening(false);
    }
  }

  const previews = useMemo(() => {
    const words = filter.toLowerCase().split(/\s+/).filter(Boolean);
    return (list?.previews ?? []).filter(item => {
      const text = (titleOf(item) + ' ' + item.file).toLowerCase();
      return words.every(word => text.includes(word));
    });
  }, [list, filter]);
  const count = list?.previews.length ?? 0;
  const shown = list?.previews.find(item => item.id === list.shown);

  if (list && !count) {
    return (
      <p className="px-1 py-3 text-[12px] text-secondary">
        This app has no previews. Add a <code>#Preview</code> to a Swift file to open its view here without going through the app.
      </p>
    );
  }
  return (
    <>
      <div className="inspector-bar flex flex-none items-center gap-1.5">
        <MacFilterField value={filter} onChange={setFilter} placeholder="Filter" ariaLabel="Filter previews" />
      </div>
      <ul className="preview-cards thin-scroll" aria-label="Previews" aria-busy={!list}>
        {previews.map(preview => (
          <PreviewCard key={preview.id} preview={preview} shown={preview === shown} disabled={opening}
            version={version} callTool={callTool} open={() => void open(preview.id)} />
        ))}
      </ul>
      {list && !previews.length && <p className="px-1 text-center text-[11.5px] text-secondary">No matching previews.</p>}
      <footer className="inspector-footer flex flex-none items-center gap-2 min-h-[36px] mt-auto -mx-3 pl-3.5 pr-2 py-1 border-t border-separator">
        <span className="inspector-status flex-1 min-w-0 text-[11px] text-secondary break-words" role="status">
          {problem || unread || (!list ? 'Reading the previews…' : shown ? 'Showing ' + titleOf(shown) : 'Showing the app')}
        </span>
        <button type="button" className="push-button small" disabled={!shown || opening} onClick={() => void open('')}>Show App</button>
      </footer>
    </>
  );
}
