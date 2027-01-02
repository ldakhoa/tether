// The app's previews, each with a picture, and all looks of the screen that the device shows.
// Choosing a picture opens it on the device.
import { useEffect, useLayoutEffect, useMemo, useRef, useState, useSyncExternalStore } from 'react';
import { bytesToDataUrl } from '../lib/review.ts';
import { parseJSON, replyText } from '../lib/tools.ts';
import { MacFilterField, MacSegmentedControl } from '../ui/MacControls.tsx';
import { MacSelect } from '../ui/MacSelect.tsx';
import { errorMessage, type CallTool } from '../types.ts';
import type { AppPreview } from './appScreen.ts';
import { deviceChanges, onDeviceChange } from './changes.ts';
import { editNews, onEditNews } from './edits.ts';
import { DISPLAYS, languageName, looks, otherLanguages, type DisplayName, type LookArgs, type PreviewList } from './looks.ts';

export const titleOf = ({ name, file }: AppPreview) => name ?? file.replace(/\.swift$/, '');
const placeOf = ({ file, line }: AppPreview) => file + (line ? ':' + line : '');

/** What `capture_preview` takes. Without an identifier it is the app as it opens. */
type Subject = LookArgs & { id?: string };

/** What was chosen here. A look on another display selects its simulator, which has a tab of its own. */
const chosen = { mode: 'previews' as 'previews' | 'looks', language: '', scrolled: 0 };

/** The pictures of one version of the app, by what they show. */
const taken = { version: -1, pictures: new Map<string, string>() };

/** Taken once it is scrolled to, and again after each edit. What failed is tried again by the next card for it. */
function usePicture(subject: Subject, settings: string, version: number, callTool: CallTool) {
  const frame = useRef<HTMLSpanElement>(null);
  const args = JSON.stringify(subject);
  const [picture, setPicture] = useState(() => ({ image: taken.pictures.get(settings + args) ?? '', problem: '' }));
  useEffect(() => {
    if (taken.version !== version) Object.assign(taken, { version, pictures: new Map() });
    const known = taken.pictures.get(settings + args);
    if (known) return setPicture({ image: known, problem: '' });
    let current = true;
    const observer = new IntersectionObserver(entries => {
      if (!entries.some(entry => entry.isIntersecting)) return;
      observer.disconnect();
      callTool('capture_preview', JSON.parse(args)).then(result => {
        replyText(result, 'picture');
        const [image] = result.type === 'tool' ? result.images ?? [] : [];
        if (!image) return;
        const url = bytesToDataUrl(image.data, image.mimeType);
        if (taken.version === version) taken.pictures.set(settings + args, url);
        if (current) setPicture({ image: url, problem: '' });
      }).catch(error => { if (current) setPicture({ image: '', problem: errorMessage(error) }); });
    });
    observer.observe(frame.current!);
    return () => { current = false; observer.disconnect(); };
  }, [args, settings, version, callTool]);
  return { frame, ...picture };
}

function PictureCard({ subject, title, place, shown, disabled, settings, version, callTool, open }: {
  subject: Subject; title: string; place?: string; shown: boolean; disabled: boolean; settings: string; version: number;
  callTool: CallTool; open: () => void;
}) {
  const { frame, image, problem } = usePicture(subject, settings, version, callTool);
  return (
    <li>
      <button type="button" className="preview-card" aria-pressed={shown} disabled={disabled} onClick={open}>
        <span ref={frame} className="preview-picture">
          {image ? <img src={image} alt="" draggable={false} /> : problem}
        </span>
        <span className="preview-name">{title}</span>
        {place && <span className="preview-place">{place}</span>}
      </button>
    </li>
  );
}

export default function PreviewsTab({ deviceId, callTool, onSelectDevice }: {
  deviceId: string; callTool: CallTool; onSelectDevice: (id: string) => void;
}) {
  const { version } = useSyncExternalStore(onEditNews, editNews);
  const changes = useSyncExternalStore(onDeviceChange, deviceChanges);
  const [list, setList] = useState<PreviewList | null>(null);
  const [mode, setMode] = useState(chosen.mode);
  const [language, setLanguage] = useState(chosen.language);
  const [filter, setFilter] = useState('');
  const [opening, setOpening] = useState(false);
  const [problem, setProblem] = useState('');
  const [unread, setUnread] = useState('');
  Object.assign(chosen, { mode, language });

  // An edit can mend a preview that stopped.
  useEffect(() => { setProblem(''); }, [version]);

  useEffect(() => {
    let current = true;
    callTool('list_previews').then(result => {
      if (!current) return;
      setList(parseJSON<PreviewList>(result, 'list of previews'));
      setUnread('');
    }).catch(error => { if (current) setUnread(errorMessage(error)); });
    return () => { current = false; };
  }, [version, changes, callTool]);

  async function run(tool: string, args: Record<string, unknown>, after: (answer: string) => void) {
    setOpening(true);
    setProblem('');
    try {
      after(replyText(await callTool(tool, args), 'answer'));
    } catch (error) {
      setProblem(errorMessage(error));
    } finally {
      setOpening(false);
    }
  }

  function open(id: string) {
    setList(before => before && { ...before, shown: id || undefined });
    void run('open_preview', { id }, () => {});
  }

  function openLook(look: Required<LookArgs>) {
    void run('open_look', { ...look }, device => {
      if (device === deviceId) setList(before => before && { ...before, now: look });
      else onSelectDevice(device);
    });
  }

  const previews = useMemo(() => {
    const words = filter.toLowerCase().split(/\s+/).filter(Boolean);
    return (list?.previews ?? []).filter(item => {
      const text = (titleOf(item) + ' ' + item.file).toLowerCase();
      return words.every(word => text.includes(word));
    });
  }, [list, filter]);
  const shown = list?.previews.find(item => item.id === list.shown);
  const languages = useMemo(() => otherLanguages(list?.languages ?? [], navigator.language), [list]);
  const other = languages.includes(language) ? language : languages[0] ?? '';
  const card = { settings: JSON.stringify(list?.settings), version, callTool, disabled: opening };
  const scroller = useRef<HTMLDivElement>(null);
  const ready = Boolean(list);
  const previewCount = list?.previews.length ?? 0;
  useLayoutEffect(() => { if (ready) scroller.current!.scrollTop = chosen.scrolled; }, [ready]);

  function change(next: typeof mode) {
    setMode(next);
    chosen.scrolled = scroller.current!.scrollTop = 0;
  }

  return (
    <>
      <div className="inspector-bar flex flex-none items-center gap-1.5">
        <MacSegmentedControl ariaLabel="Pictures" value={mode} onChange={change}
          options={[{ value: 'previews', label: 'Previews' }, { value: 'looks', label: 'Looks' }]} />
      </div>
      {mode === 'previews' && previewCount > 0 && (
        <div className="inspector-bar flex flex-none items-center">
          <MacFilterField value={filter} onChange={setFilter} placeholder="Filter" ariaLabel="Filter previews" />
        </div>
      )}
      {mode === 'looks' && languages.length > 1 && (
        <label className="flex flex-none items-center justify-between gap-2 min-h-[28px] text-[12px]">
          Other Language
          <MacSelect variant="inline" ariaLabel="Other language" value={other} onValueChange={setLanguage}
            options={languages.map(value => ({ value, label: languageName(value) }))} />
        </label>
      )}
      <div ref={scroller} className="preview-scroll thin-scroll" aria-busy={!list} onScroll={event => { chosen.scrolled = event.currentTarget.scrollTop; }}>
        {mode === 'previews' && previewCount > 0 && (
          <ul className="preview-cards" aria-label="Previews">
            {previews.map(preview => (
              <PictureCard key={preview.id} {...card} subject={{ id: preview.id, ...list?.now }} title={titleOf(preview)} place={placeOf(preview)}
                shown={preview === shown} open={() => open(preview.id)} />
            ))}
          </ul>
        )}
        {mode === 'previews' && list && !previews.length && (
          <p className="px-1 py-3 text-[12px] text-secondary">
            {previewCount ? 'No matching previews.' : <>This app has no previews. Add a <code>#Preview</code> to a Swift file to open its view here without going through the app.</>}
          </p>
        )}
        {mode === 'looks' && list && (Object.keys(DISPLAYS) as DisplayName[]).map(display => (
          <section key={display} aria-label={DISPLAYS[display].title}>
            <h3 className="preview-display">{DISPLAYS[display].title}</h3>
            <ul className="preview-cards">
              {looks(other).map(({ title, look }) => (
                <PictureCard key={title} {...card} subject={{ id: shown?.id, display, ...look }} title={title}
                  shown={same({ display, ...look }, list.now)} open={() => openLook({ display, ...look })} />
              ))}
            </ul>
          </section>
        ))}
      </div>
      <footer className="inspector-footer flex flex-none items-center gap-2 min-h-[36px] mt-auto -mx-3 pl-3.5 pr-2 py-1 border-t border-separator">
        <span className="inspector-status flex-1 min-w-0 text-[11px] text-secondary break-words" role="status">
          {problem || unread || (!list ? 'Reading the previews…' : shown ? 'Showing ' + titleOf(shown) : 'Showing the app')}
        </span>
        <button type="button" className="push-button small" disabled={!shown || opening} onClick={() => open('')}>Show App</button>
      </footer>
    </>
  );
}

function same(look: Required<LookArgs>, now: Required<LookArgs>) {
  return (Object.keys(look) as (keyof LookArgs)[]).every(name => look[name] === now[name]);
}
