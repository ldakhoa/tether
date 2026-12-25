import { Download, Link2, Loader2, Paperclip, RefreshCw, X } from 'lucide-react';
import { memo, useEffect, useLayoutEffect, useRef, useState } from 'react';
import type { FormEvent } from 'react';
import { FleetRequestError } from './fleetRequest.ts';
import {
  commentPath, dayLabel, deleteComment, IMAGE_TYPES, imageProblem, postComment, readComments, readRecordings, recordingExpiry,
  type BuildComment, type BuildRecording,
} from './fleetReview.ts';
import { formatBytes } from './formatBytes.ts';
import { errorMessage } from './wording.ts';
import { MacSegmentedControl } from './MacControls.tsx';
import { MacTooltip } from './MacTooltip.tsx';

const sections = [
  { value: 'comments', label: 'Comments' },
  { value: 'recordings', label: 'Recordings' },
] as const;
type Section = typeof sections[number]['value'];
type Feed = { comments: BuildComment[] } | { recordings: BuildRecording[] };
const clock = new Intl.DateTimeFormat(undefined, { hour: 'numeric', minute: '2-digit' });
const dateTime = new Intl.DateTimeFormat(undefined, { dateStyle: 'medium', timeStyle: 'short' });

function lostAccess(error: unknown) {
  return error instanceof FleetRequestError && (error.status === 401 || error.status === 403);
}

function CommentEditor({ buildId, hidden, onPosted, onDenied }: {
  buildId: number;
  hidden: boolean;
  onPosted: (id: number) => void;
  onDenied: () => void;
}) {
  const [draft, setDraft] = useState('');
  const [image, setImage] = useState<File | null>(null);
  const [problem, setProblem] = useState('');
  const [posting, setPosting] = useState(false);
  const input = useRef<HTMLInputElement>(null);
  const pending = useRef<AbortController | null>(null);
  useLayoutEffect(() => () => pending.current?.abort(), []);

  function attach(file: File | null) {
    const failure = file && imageProblem(file);
    setProblem(failure ?? '');
    if (!failure) setImage(file);
  }

  async function submit(event: FormEvent) {
    event.preventDefault();
    if (pending.current) return;
    const controller = new AbortController();
    pending.current = controller;
    setPosting(true);
    setProblem('');
    try {
      const id = await postComment(buildId, draft, image, controller.signal);
      if (controller.signal.aborted) return;
      setDraft('');
      setImage(null);
      onPosted(id);
    } catch (failure) {
      if (controller.signal.aborted) return;
      if (lostAccess(failure)) onDenied();
      else setProblem(`Couldn’t post the comment. ${errorMessage(failure)}`);
    } finally {
      pending.current = null;
      if (!controller.signal.aborted) setPosting(false);
    }
  }

  return <form hidden={hidden} className="flex max-h-[55%] shrink-0 flex-col gap-2 overflow-y-auto border-t border-separator px-1 py-2.5" onSubmit={submit}>
    <textarea rows={2} className="mac-input h-auto min-h-12 shrink-0 resize-none py-1.5" aria-label="Leave a comment"
      placeholder="Leave a comment…" value={draft} disabled={posting} maxLength={10000}
      onChange={event => setDraft(event.target.value)} />
    <input ref={input} type="file" accept={IMAGE_TYPES.join(',')} hidden aria-label="Comment image" disabled={posting}
      onChange={event => {
        const file = event.target.files?.[0];
        if (file) attach(file);
        event.target.value = '';
      }} />
    {image && <div className="flex items-center gap-1 text-secondary">
      <span className="min-w-0 truncate" title={image.name}>{image.name}</span>
      <span className="shrink-0">· {formatBytes(image.size)}</span>
      <button type="button" aria-label="Remove image" disabled={posting} className="grid size-6 shrink-0 place-items-center rounded-md hover:bg-hover"
        onClick={() => attach(null)}><X size={14} aria-hidden /></button>
    </div>}
    {problem && <p role="alert" className="wrap-anywhere text-error">{problem}</p>}
    <div className="flex flex-wrap items-center justify-between gap-1">
      <MacTooltip label="One PNG, JPEG or WebP up to 5 MB" side="top">
        <button type="button" className="push-button small" disabled={posting} onClick={() => input.current?.click()}>
          <Paperclip size={13} aria-hidden />{image ? 'Replace Image' : 'Attach Image'}
        </button>
      </MacTooltip>
      <button type="submit" className="push-button small primary" disabled={posting || (!draft.trim() && !image)}>
        {posting ? 'Posting…' : 'Post Comment'}
      </button>
    </div>
  </form>;
}

function DeleteComment({ item, onDeleted }: { item: BuildComment; onDeleted: (id: number) => void }) {
  const [reviewing, review] = useState(false);
  const [pending, send] = useState(false);
  const [error, fail] = useState('');
  const trigger = useRef<HTMLButtonElement>(null);
  const request = useRef<AbortController | null>(null);
  useEffect(() => () => request.current?.abort(), []);
  function close() {
    if (pending) return;
    review(false);
    fail('');
    trigger.current?.focus();
  }
  async function remove() {
    if (request.current) return;
    const controller = request.current = new AbortController();
    send(true);
    try {
      await deleteComment(item, controller.signal);
      if (controller.signal.aborted) return;
      review(false);
      trigger.current?.closest<HTMLElement>('[role="region"]')?.focus();
      onDeleted(item.id);
    } catch (failure) {
      if (!controller.signal.aborted) fail(errorMessage(failure));
    } finally {
      request.current = null;
      send(false);
    }
  }
  return <>
    <button type="button" ref={trigger} aria-expanded={reviewing} className="push-button small"
      aria-label={'Delete comment by ' + item.author} onClick={() => reviewing ? close() : review(true)}>Delete…</button>
    {reviewing && <div className="flex w-full flex-wrap items-center gap-2 py-1" role="group"
      aria-label="Confirm comment deletion" onKeyDown={event => {
        if (event.key === 'Escape') { event.stopPropagation(); close(); }
      }}>
      <p>Delete this comment{item.image && ' and its image'} permanently?</p>
      {error && <p role="alert" className="text-error">{error}</p>}
      <button type="button" autoFocus className="push-button small" disabled={pending} onClick={close}>{error ? 'Close' : 'Cancel'}</button>
      {!error && <button type="button" className="push-button small" disabled={pending}
        onClick={remove}>{pending ? 'Deleting…' : 'Delete comment'}</button>}
    </div>}
  </>;
}

function Comments({ items, buildId, highlight, onDeleted }: {
  items: BuildComment[]; buildId: number; highlight: number | null; onDeleted: (id: number) => void;
}) {
  const [feedback, setFeedback] = useState<{ text: string } | null>(null);
  const [focused, setFocused] = useState<number | null>(null);
  const target = useRef<HTMLElement>(null);
  const found = highlight !== null && items.some(item => item.id === highlight);
  useEffect(() => {
    if (!found || !highlight) return;
    target.current?.scrollIntoView({ block: 'center' });
    setFocused(highlight);
    const timer = setTimeout(() => setFocused(null), 2400);
    return () => clearTimeout(timer);
  }, [highlight, found]);
  useEffect(() => {
    if (!feedback) return;
    const timer = setTimeout(() => setFeedback(null), 2400);
    return () => clearTimeout(timer);
  }, [feedback]);

  async function copyLink(id: number) {
    try {
      await navigator.clipboard.writeText(location.origin + commentPath(buildId, id));
      setFeedback({ text: 'Link copied' });
    } catch {
      setFeedback({ text: 'Could not copy link' });
    }
  }

  const today = new Date();
  return <>
    {highlight && !found ? <p role="status" className="py-3 text-center text-secondary">This comment is no longer available.</p>
      : !items.length && <p className="py-6 text-center text-secondary">No comments on this build yet.</p>}
    {items.map((item, index) => {
      const posted = new Date(item.createdAt * 1000);
      const startsDay = !index || new Date(items[index - 1].createdAt * 1000).toDateString() !== posted.toDateString();
      return <div key={item.id}>
        {startsDay && <h3 className="pt-3 pb-1 text-[11px] font-semibold text-secondary">{dayLabel(posted, today)}</h3>}
        <article id={`comment-${item.id}`} ref={highlight === item.id ? target : null}
          className={`group/comment rounded-lg px-2 py-1.5 wrap-anywhere ${focused === item.id ? 'bg-accent/10 ring-1 ring-accent' : 'hover:bg-hover'}`}>
          <div className="flex flex-wrap items-center gap-1.5">
            {item.picture && <img loading="lazy" src={item.picture} alt="" width={20} height={20}
              onError={event => { event.currentTarget.hidden = true; }} className="size-5 rounded-full object-cover" />}
            <strong className="min-w-0 font-semibold">{item.author}</strong>
            <time className="shrink-0 text-[11px] text-secondary" dateTime={posted.toISOString()}>{clock.format(posted)}</time>
            <MacTooltip label="Copy Link to Comment">
              <button type="button" aria-label="Copy link to comment" onClick={() => void copyLink(item.id)}
                className="ml-auto grid size-6 shrink-0 place-items-center rounded-md text-secondary hover:bg-pressed pointer-fine:opacity-0 group-hover/comment:opacity-100 focus-visible:opacity-100">
                <Link2 size={14} aria-hidden />
              </button>
            </MacTooltip>
            {item.canDelete && <DeleteComment item={item} onDeleted={onDeleted} />}
          </div>
          {item.body && <p className="select-text whitespace-pre-wrap">{item.body}</p>}
          {item.image && <a href={item.image} target="_blank" rel="noopener noreferrer" className="mt-1.5 block w-fit max-w-full">
            <img loading="lazy" src={item.image} alt={`Image from ${item.author}`} className="max-h-48 max-w-full rounded-lg" />
          </a>}
        </article>
      </div>;
    })}
    {feedback && <p role="status" className="sticky bottom-1 mx-auto w-fit rounded-lg border border-separator bg-elevated px-3 py-1 shadow-sm">{feedback.text}</p>}
  </>;
}

function Recordings({ items }: { items: BuildRecording[] }) {
  const now = Date.now() / 1000;
  const current = items.filter(item => item.expiresAt > now);
  return <>
    <p className="py-3 text-secondary">{!current.length && 'No recordings yet. '}Shared recordings are available for 72 hours.</p>
    {current.map(item => <article key={item.id} className="flex flex-wrap items-center gap-2 border-t border-separator py-3">
      <div className="min-w-0 flex-1 basis-32 wrap-anywhere">
        {item.author && <strong className="font-semibold">{item.author}</strong>}
        <p className="text-secondary">{dateTime.format(item.createdAt * 1000)}</p>
        <p className="text-secondary" title={dateTime.format(item.expiresAt * 1000)}>
          {formatBytes(item.fileSize)} · {recordingExpiry(item.expiresAt, now)}
        </p>
      </div>
      <a href={item.url} download className="push-button small"
        aria-label={item.author ? `Download recording by ${item.author}` : `Download recording from ${dateTime.format(item.createdAt * 1000)}`}>
        <Download size={13} aria-hidden />Download
      </a>
    </article>)}
  </>;
}

export const FleetReview = memo(function FleetReview({ buildId, active = true, uploadRevision = 0, linkedComment = null }: {
  buildId: number;
  active?: boolean;
  uploadRevision?: number;
  linkedComment?: number | null;
}) {
  const [section, setSection] = useState<Section>('comments');
  const [highlight, setHighlight] = useState(linkedComment);
  const [revision, setRevision] = useState(0);
  const [feed, setFeed] = useState<Feed | null>(null);
  const [loading, setLoading] = useState(false);
  const [problem, setProblem] = useState('');
  const [denied, setDenied] = useState(false);
  const change = section === 'comments' ? highlight : uploadRevision;

  useEffect(() => setHighlight(linkedComment), [linkedComment]);

  function deleted(id: number) {
    // Keep the list mounted so another comment doesn't scroll back into view.
    setFeed(current => current && 'comments' in current
      ? { comments: current.comments.filter(item => item.id !== id) } : current);
    setHighlight(current => current === id ? null : current);
    setRevision(value => value + 1);
  }

  useLayoutEffect(() => {
    if (!active || denied) return;
    const controller = new AbortController();
    const { signal } = controller;
    let busy = false;
    async function load() {
      if (busy || document.hidden) return;
      busy = true;
      setLoading(true);
      try {
        const latest = section === 'comments' ? { comments: await readComments(buildId, signal) }
          : { recordings: await readRecordings(buildId, signal) };
        if (!signal.aborted) {
          setFeed(latest);
          setProblem('');
        }
      } catch (failure) {
        if (signal.aborted) return;
        if (lostAccess(failure)) setDenied(true);
        else setProblem(`Couldn’t load ${section}. ${errorMessage(failure)}`);
      } finally {
        busy = false;
        if (!signal.aborted) setLoading(false);
      }
    }
    void load();
    const timer = setInterval(load, 30_000);
    document.addEventListener('visibilitychange', load);
    return () => {
      controller.abort();
      clearInterval(timer);
      document.removeEventListener('visibilitychange', load);
    };
  }, [active, buildId, section, revision, change, denied]);

  if (denied) return <p role="alert" className="p-3 text-xs text-error">Review access ended. <a className="underline" href="/account">Sign in again</a>.</p>;
  const label = `Refresh ${section}`;
  return <div className="flex min-h-0 flex-1 flex-col text-[12px] text-primary">
    <div className="flex shrink-0 items-center gap-1.5 px-1 pb-1">
      <div className="min-w-0 flex-1 sm:max-w-80">
        <MacSegmentedControl value={section} options={sections} ariaLabel="Build review" onChange={next => {
          if (next === section) return;
          setFeed(null);
          setProblem('');
          setSection(next);
        }} />
      </div>
      <MacTooltip label={label}>
        <button type="button" className="grid size-7 shrink-0 place-items-center rounded-md text-secondary hover:bg-hover"
          disabled={loading} aria-label={label} onClick={() => setRevision(value => value + 1)}>
          {loading ? <Loader2 size={14} aria-hidden className="animate-spin" /> : <RefreshCw size={14} aria-hidden />}
        </button>
      </MacTooltip>
    </div>
    <div className="thin-scroll min-h-0 flex-1 overflow-y-auto overscroll-contain px-1 py-0.5" aria-busy={loading} role="region" tabIndex={-1}
      aria-label={section === 'comments' ? 'Build comments' : 'Build recordings'}>
      {problem && <p className="py-2 wrap-anywhere text-error" role="alert">{problem}</p>}
      {!feed && loading && <p className="py-4 text-center text-secondary" role="status">Loading {section}…</p>}
      {feed && ('comments' in feed ? <Comments buildId={buildId} items={feed.comments} highlight={highlight} onDeleted={deleted} />
        : <Recordings items={feed.recordings} />)}
    </div>
    <CommentEditor hidden={section !== 'comments'} buildId={buildId} onPosted={setHighlight} onDenied={() => setDenied(true)} />
  </div>;
});
