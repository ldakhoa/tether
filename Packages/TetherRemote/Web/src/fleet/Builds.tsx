import { ArrowLeft, Box, Boxes, ChevronRight, ListChecks, Timer } from 'lucide-react';
import { memo, useState } from 'react';
import { createPortal } from 'react-dom';
import { FleetReview } from '../components/FleetReview.tsx';
import { MacFilterField } from '../ui/MacControls.tsx';
import { MacSelect } from '../ui/MacSelect.tsx';
import type { BuildLibrary, BuildRow } from './dashboard.ts';

type Catalog = Extract<BuildLibrary, { apps: unknown }>;

function Apps({ catalog }: { catalog: Catalog }) {
  const { apps, selected, selectApp } = catalog;
  const [search, setSearch] = useState('');
  const filterable = apps.length > 6;
  const words = filterable ? search.trim().toLowerCase() : '';
  const visible = words ? apps.filter(app => app.name.toLowerCase().includes(words)) : apps;
  return <>
    <div className="fleet-app-picker">
      <MacSelect variant="boxed" ariaLabel="App" value={selected == null ? null : String(selected)}
        options={apps.map(app => ({ value: String(app.id), label: app.name }))}
        onValueChange={value => selectApp(Number(value))} />
    </div>
    <div className="fleet-app-list">
      {filterable && <div className="mb-2 flex"><MacFilterField value={search} placeholder="Find an app" ariaLabel="Find an app" onChange={setSearch} /></div>}
      {visible.map(app => <button type="button" key={app.id} aria-pressed={selected === app.id} onClick={() => selectApp(app.id)}
        className="flex w-full items-center gap-2 rounded-lg px-2 py-2 text-left text-[13px] hover:bg-hover aria-pressed:bg-selection aria-pressed:font-medium aria-pressed:text-accent-text">
        <Box size={15} className="shrink-0" aria-hidden /><span className="min-w-0 wrap-anywhere">{app.name}</span>
      </button>)}
      {!visible.length && <p className="px-2 py-1.5 text-xs text-secondary">No matching apps</p>}
    </div>
  </>;
}

function Build({ build, review = false }: { build: BuildRow; review?: boolean }) {
  return <article className="flex flex-wrap items-center gap-3 px-4 py-3">
    <div className="min-w-0 flex-1 basis-44 wrap-anywhere">
      {review ? <h2 className="text-base font-semibold">{build.title}</h2> :
        <button type="button" onClick={build.open} className="text-left font-medium text-accent-text hover:underline">{build.title}</button>}
      <div className="mt-1 text-xs text-secondary">{build.detail}</div>
      {build.original && <div className="mt-1 text-xs text-secondary">{build.original}</div>}
      {build.deletion && <div className="countdown mt-1 flex items-center gap-1 text-xs"><Timer size={13} aria-hidden />{build.deletion}</div>}
    </div>
    <div className="flex flex-wrap items-center gap-2">
      <span className="fleet-review-status" data-status={build.status}>{build.status}</span>
      {build.edit && <button type="button" className="push-button small" onClick={build.edit}>Edit…</button>}
      <button type="button" className="push-button small primary" disabled={!build.test} onClick={build.test ?? undefined}
        title={build.status === 'Done' ? 'Reopen the review to test this build again.' : undefined}>Test…</button>
    </div>
    {review && <div className="flex w-full flex-wrap items-center gap-2 border-t border-separator pt-3">
      <a className="push-button small" href={`/?build=${build.id}#runs`}><ListChecks size={14} aria-hidden />Flow Runs</a>
      {build.schedule && <button type="button" className="push-button small ml-auto" onClick={build.schedule}>
        {build.deletion ? 'Keep Build…' : 'Schedule Deletion…'}
      </button>}
    </div>}
  </article>;
}

function Releases({ catalog }: { catalog: Catalog }) {
  if (!catalog.items) return null;
  const versions = new Map<string, BuildRow[]>();
  for (const build of catalog.items) {
    const group = versions.get(build.version);
    if (group) group.push(build);
    else versions.set(build.version, [build]);
  }
  return <div className="mt-3 grid min-w-0 gap-3">
    {[...versions].map(([version, items], index) => <details key={version} open={index === 0} className="fleet-card group min-w-0">
      <summary className="flex cursor-pointer list-none items-center gap-2 px-4 py-3 font-semibold">
        <ChevronRight size={14} className="shrink-0 text-secondary group-open:rotate-90" aria-hidden />
        <span className="min-w-0 wrap-anywhere">{version}</span>
        <span className="ml-auto text-xs font-normal text-secondary">{items.length} {items.length === 1 ? 'build' : 'builds'}</span>
      </summary>
      <div className="divide-y divide-separator border-t border-separator">
        {items.map(build => <Build key={build.id} build={build} />)}
      </div>
    </details>)}
    {!catalog.items.length && <div className="fleet-card flex flex-col items-center gap-2 p-7 text-center text-secondary">
      <Boxes size={26} aria-hidden />{catalog.empty}
    </div>}
    {(catalog.previous || catalog.next) && <div className="flex flex-wrap items-center gap-2">
      <button type="button" className="push-button small" onClick={catalog.previous ?? undefined} disabled={!catalog.previous}>Previous</button>
      <span className="text-xs tabular-nums text-secondary">Page {catalog.page} of {catalog.pages}</span>
      <button type="button" className="push-button small" onClick={catalog.next ?? undefined} disabled={!catalog.next}>Next</button>
    </div>}
  </div>;
}

export const Builds = memo(function Builds({ library }: { library: BuildLibrary | null }) {
  if (!library) return null;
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
