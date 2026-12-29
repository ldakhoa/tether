import { MemberPicture } from './MemberPicture.tsx';
import { useNoAnswerCleared } from './hubHooks.ts';
import { Button, buttonVariants } from './components/ui/button.tsx';
import { Choice, SearchField } from './Filters.tsx';
import { AppsResize } from './SidebarResize.tsx';
import { Badge } from './components/ui/badge.tsx';
import { ArrowLeft, Box, Boxes, ChevronRight, Eye, Image, ListChecks, MonitorSmartphone, Timer, Upload } from 'lucide-react';
import { memo, useEffect, useState } from 'react';
import { createPortal } from 'react-dom';
import { FleetReview } from '../../../Packages/TetherWebShared/FleetReview.tsx';
import type { BuildLibrary, BuildPreview, BuildRow } from './dashboard.ts';
import { PreviewDialog, usePreviewSelection } from './PreviewDialog.tsx';
import { Tooltip } from './components/ui/tooltip.tsx';
import { commentPath } from '../../../Packages/TetherWebShared/fleetReview.ts';

type Catalog = Extract<BuildLibrary, { apps: unknown }>;

function Apps({ catalog }: { catalog: Catalog }) {
  const { apps, selected, selectApp } = catalog;
  const [search, setSearch] = useState('');
  const filterable = apps.length > 6;
  const words = filterable ? search.trim().toLowerCase() : '';
  const visible = words ? apps.filter(app => app.name.toLowerCase().includes(words)) : apps;
  return <>
    <div className="fleet-app-picker">
      <Choice ariaLabel="App" value={selected == null ? null : String(selected)}
        options={apps.map(app => ({ value: String(app.id), label: app.name }))}
        onValueChange={value => selectApp(Number(value))} />
    </div>
    <div className="fleet-app-list">
      {filterable && <div className="mb-2 flex"><SearchField group="apps" value={search} placeholder="Find an app" ariaLabel="Find an app" onChange={setSearch} /></div>}
      {visible.map(app => <button type="button" key={app.id} data-list-item="apps" data-list-key={`app:${app.id}`} aria-pressed={selected === app.id} onClick={() => selectApp(app.id)}
        className="flex w-full items-center gap-2 rounded-lg px-2 py-2 text-left text-sm hover:bg-muted aria-pressed:bg-accent aria-pressed:font-medium aria-pressed:text-accent-text">
        <Box size={15} className="shrink-0" aria-hidden /><span className="min-w-0 wrap-anywhere">{app.name}</span>
      </button>)}
      {!visible.length && <p className="px-2 py-2 text-xs text-secondary">No matching apps</p>}
      <AppsResize />
    </div>
  </>;
}

function Build({ build, review = false, preview }: { build: BuildRow; review?: boolean; preview?: () => void }) {
  return <article className="flex flex-wrap items-center gap-2 p-2 hover:bg-muted/60">
    <div className="min-w-0 flex-1 basis-44 wrap-anywhere">
      {review ? <h2 className="text-sm font-semibold">{build.title}</h2> :
        <button type="button" data-list-item="main" data-list-key={`build:${build.id}`} onClick={build.open}
          aria-keyshortcuts={preview ? 'Space' : undefined} onKeyDown={event => {
            if (!preview || event.key !== ' ' || event.altKey || event.metaKey || event.ctrlKey || event.shiftKey || event.nativeEvent.isComposing) return;
            event.preventDefault();
            if (!event.repeat) preview();
          }} className="text-left font-medium text-accent-text hover:underline">{build.title}</button>}
      <div className="mt-1 text-xs text-secondary">{build.detail}</div>
      {build.original && <div className="mt-1 text-xs text-secondary">{build.original}</div>}
      {build.deletion && <div className="countdown mt-1 flex items-center gap-1 text-xs"><Timer size={13} aria-hidden />{build.deletion}</div>}
    </div>
    <div className="flex flex-wrap items-center gap-2">
      <Badge className="fleet-review-status" data-status={build.status}>{build.status}</Badge>
      {preview && <Tooltip label={<>Preview build <kbd>Space</kbd></>}>
        <Button variant="ghost" size="icon-sm" aria-label={`Preview build: ${build.title}`} aria-haspopup="dialog" onClick={preview}><Eye size={15} aria-hidden /></Button>
      </Tooltip>}
      {build.edit && <Button variant="outline" size="sm" onClick={build.edit}>Edit…</Button>}
      <Button size="sm" disabled={!build.test} onClick={build.test ?? undefined}
        title={build.deviceOnly ? 'This build requires a lab device. Browser testing uses virtual devices.' : build.status === 'Done' ? 'Reopen the review to test this build again.' : undefined}>Test…</Button>
    </div>
    {review && <div className="flex w-full flex-wrap items-center gap-2 border-t border-separator pt-3">
      <a className={buttonVariants({ variant: 'outline', size: 'sm' })} href={`/?build=${build.id}#runs`}><ListChecks size={14} aria-hidden />Flow Runs</a>
      {build.unavailable ? <span className="text-xs text-secondary">{build.unavailable}</span> :
        <a className={buttonVariants({ variant: 'outline', size: 'sm' })} download href={`/api/v1/builds/${build.id}/file`}>Download build</a>}
      {build.previewDeletion && <Button variant="outline" size="sm" aria-haspopup="dialog" onClick={build.previewDeletion}>Preview Deletion…</Button>}
      {build.schedule && <Button variant="outline" size="sm" className="ml-auto" onClick={build.schedule}>
        {build.deletion ? 'Keep Build…' : 'Schedule Deletion…'}
      </Button>}
      {build.remove && <Button variant="ghost" size="sm" className="text-error" onClick={build.remove}>Delete Build…</Button>}
    </div>}
  </article>;
}

function ReviewPreview({ id, load }: { id: number; load: (id: number, signal: AbortSignal) => Promise<BuildPreview> }) {
  const [review, setReview] = useState<BuildPreview | null>(null);
  const [error, setError] = useState('');
  const [attempt, retry] = useState(0);
  useNoAnswerCleared(error, setError, () => retry(value => value + 1));
  useEffect(() => {
    const request = new AbortController();
    load(id, request.signal).then(result => {
      if (!request.signal.aborted) setReview(result);
    }).catch(reason => {
      if (!request.signal.aborted) setError(reason instanceof Error ? reason.message : 'Unable to load review.');
    });
    return () => request.abort();
  }, [id, load, attempt]);
  if (error) return <div role="alert" className="flex items-center justify-between gap-3 p-4">{error}
    <Button variant="outline" size="sm" onClick={() => { setError(''); retry(value => value + 1); }}>Retry</Button>
  </div>;
  if (!review) return <p role="status" className="p-4 text-secondary">Loading review…</p>;
  return <div className="wrap-anywhere py-4">
    <div className="flex flex-wrap items-center gap-x-3 gap-y-1">
      <h3 className="text-sm font-semibold">{review.name}</h3>
      <Badge className="fleet-review-status" data-status={review.status}>{review.status}</Badge>
    </div>
    <p className="mt-1 text-sm">{review.title}</p>
    <div className="mt-1 space-y-1 text-xs text-secondary">
      {review.bundle && <p className="font-mono">{review.bundle}</p>}
      <p>{review.detail}</p>
      {review.original && <p>{review.original}</p>}
      {review.deletion && <p className="countdown">{review.deletion}</p>}
    </div>
    <div className="mt-4 flex flex-wrap items-center justify-between gap-2 border-t border-border pt-3 text-xs text-secondary">
      <span>{review.total} {review.total === 1 ? 'comment' : 'comments'} · {review.recordings} {review.recordings === 1 ? 'recording' : 'recordings'}</span>
      <a className="inline-flex items-center gap-1 text-accent-text hover:underline" href={`/?build=${id}#runs`}><ListChecks size={14} aria-hidden />Flow Runs</a>
    </div>
    {review.comments.length > 0 && <ol className="build-preview-comments mt-2 divide-y divide-separator">{review.comments.map(note => <li key={note.id}>
      <a href={commentPath(id, note.id)} className="-mx-2 block rounded-lg px-2 py-2 hover:bg-hover">
        <span className="flex flex-wrap items-center gap-x-2 text-xs">{note.authorPicture && <MemberPicture name={note.author} picture={note.authorPicture} />}<strong className="font-medium">{note.author}</strong>
          <span className="text-secondary">{note.posted}</span>
          {note.image && <span className="inline-flex items-center gap-1 text-secondary"><Image size={12} aria-hidden />Image</span>}
        </span>
        <p className="mt-1 line-clamp-3 whitespace-pre-wrap">{note.body}{note.truncated && '…'}</p>
      </a>
    </li>)}</ol>}
  </div>;
}

function Releases({ catalog }: { catalog: Catalog }) {
  const { selected, select, close } = usePreviewSelection<number>('build');
  if (selected !== null && (catalog.loading || !catalog.items?.some(item => item.id === selected))) select(null);
  if (!catalog.items) return null;
  const versions = new Map<string, BuildRow[]>();
  for (const build of catalog.items) {
    const group = versions.get(build.version);
    if (group) group.push(build);
    else versions.set(build.version, [build]);
  }
  const ordered = [...versions.values()].flat();
  const index = ordered.findIndex(item => item.id === selected);
  const current = ordered[index];
  return <div inert={catalog.loading} aria-busy={catalog.loading} className="fleet-filter-results mt-3 grid min-w-0">
    {[...versions].map(([version, items], index) => <details key={version} open={index === 0} className="fleet-group group min-w-0">
      <summary className="fleet-heading">
        <ChevronRight size={14} className="shrink-0 text-secondary group-open:rotate-90" aria-hidden />
        <span className="min-w-0 wrap-anywhere">{version}</span>
        <span className="text-xs font-normal text-secondary">{items.length} {items.length === 1 ? 'build' : 'builds'}</span>
      </summary>
      <div className="divide-y divide-separator border-b border-separator">
        {items.map(build => <Build key={build.id} build={build} preview={catalog.preview && (() => select(build.id))} />)}
      </div>
    </details>)}
    {current && catalog.preview && <PreviewDialog kind="build" itemKey={current.id} index={index} count={ordered.length}
      move={offset => select(ordered[index + offset]?.id ?? current.id)} open={current.open} close={close}
      action={<Button size="sm" onClick={current.open}>Open Build <kbd>↵</kbd></Button>}>
      <ReviewPreview id={current.id} load={catalog.preview} />
    </PreviewDialog>}
    {!catalog.items.length && <div className="fleet-empty">
      <Boxes size={26} aria-hidden />{catalog.empty}
    </div>}
    {(catalog.previous || catalog.next) && <div className="flex flex-wrap items-center gap-2">
      <Button variant="outline" size="sm" onClick={catalog.previous ?? undefined} disabled={!catalog.previous}>Previous</Button>
      <span className="text-xs tabular-nums text-secondary">Page {catalog.page} of {catalog.pages}</span>
      <Button variant="outline" size="sm" onClick={catalog.next ?? undefined} disabled={!catalog.next}>Next</Button>
    </div>}
  </div>;
}

export const Builds = memo(function Builds({ library }: { library: BuildLibrary | null }) {
  if (!library) return null;
  const waiting = document.getElementById('fleet-waiting');
  if ('apps' in library && !library.apps.length && !library.loading && waiting) return createPortal(
    <div className="mx-auto flex max-w-sm flex-col items-center gap-3 px-4 py-16 text-center">
      <div className="grid size-11 place-items-center rounded-xl border border-border bg-muted text-muted-foreground"><Box size={22} strokeWidth={1.6} aria-hidden /></div>
      <div>
        <h3 className="text-sm font-semibold">No builds yet</h3>
        <p className="mt-1 text-xs text-muted-foreground">{library.upload
          ? 'Drop an iOS app or an APK anywhere on this page, or choose a file. Its app is added automatically.'
          : 'Shared builds appear here for testing and review. You can already explore the fleet without a build.'}</p>
      </div>
      {library.upload ? <Button onClick={library.upload}><Upload size={14} aria-hidden />Upload Build…</Button> : <a className={buttonVariants()} href="#macs"><MonitorSmartphone size={14} aria-hidden />Browse Devices</a>}
    </div>, waiting,
  );
  if ('review' in library) return createPortal(<>
    <button type="button" className="mb-3 inline-flex items-center gap-1 text-xs text-accent-text hover:underline" onClick={library.back}>
      <ArrowLeft size={13} aria-hidden />All Builds
    </button>
    <div className="fleet-card mb-3"><Build build={library.review} review /></div>
    {library.panel && <div className="fleet-card fleet-review-panel flex h-[clamp(19rem,58dvh,44rem)] flex-col px-3 pt-3">
      <FleetReview key={library.review.id} buildId={library.review.id} linkedComment={library.linkedComment} />
    </div>}
  </>, document.getElementById('fleet-review')!);
  return <>
    {createPortal(<Apps catalog={library} />, document.getElementById('fleet-apps')!)}
    {createPortal(<Releases catalog={library} />, document.getElementById('fleet-releases')!)}
  </>;
});
