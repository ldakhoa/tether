import { Button, buttonVariants } from './components/ui/button.tsx';
import { Switch } from './components/ui/switch.tsx';
import { Badge } from './components/ui/badge.tsx';
import { ChevronDown, ChevronUp, CircleCheck, CircleDashed, CircleX, ClipboardCopy, ExternalLink, Eye, ListChecks, Play, Smartphone, TriangleAlert, X } from 'lucide-react';
import { memo, useContext, useEffect, useLayoutEffect, useRef, useState } from 'react';
import { FilterShortcuts } from './Filters.tsx';
import { listMove } from './listKeys.ts';
import { Tooltip } from './components/ui/tooltip.tsx';
import { CopyLink } from './CopyLink.tsx';
import { elapsed, failureCause, firstFailedStep, linkedRunTarget, outcomeLabel, requestedServices, reviewFailures, runLink } from './dashboard.ts';
import type { RunDetails, RunFlow, RunList, RunResults, RunSummary } from './dashboard.ts';

function Outcome({ result }: { result: Pick<RunSummary, 'status' | 'failureKind' | 'flaky'> }) {
  const cause = failureCause(result);
  const label = outcomeLabel(result);
  const state = label === 'Flaky' ? 'flaky' : cause === 'product' ? 'failed' : cause ?? result.status;
  const Symbol = state === 'environment' || state === 'flaky' ? TriangleAlert : state === 'failed' ? CircleX
    : state === 'passed' ? CircleCheck : CircleDashed;
  return (
    <Badge className="fleet-outcome" data-state={state}>
      <Symbol size={14} strokeWidth={2} aria-hidden />{label}
    </Badge>
  );
}

function Summary({ run, expanded = false, preview }: { run: RunSummary; expanded?: boolean; preview?: () => void }) {
  const { build, ci } = run;
  const services = requestedServices(run.serviceTier, expanded);
  const name = `${run.isCi ? ci?.provider || 'CI' : 'Local'} · ${new Date(run.createdAt * 1000).toLocaleString()}`;
  const app = build && [build.appName, build.versionName, build.buildNumber && `(${build.buildNumber})`].filter(Boolean).join(' ');
  const context = [app, run.createdBy, ci?.branch, ci?.commit?.slice(0, 10)].filter(Boolean).join(' · ');
  const failed = `${run.failed} failed${run.flakyCount ? ` (${run.flakyCount} flaky)` : ''}`;
  const counts = [`${run.total} ${run.total === 1 ? 'flow' : 'flows'}`, `${run.passed} passed`, failed, `${run.skipped} skipped`];
  if (run.finishedAt != null) counts.push(elapsed((run.finishedAt - run.createdAt) * 1000));
  return (
    <article className="fleet-card flex flex-col gap-2.5 px-4 py-3 wrap-anywhere">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <Outcome result={run} />
        <h3 className="ml-auto text-[13px] font-medium">{expanded ? name : <a data-list-item="main" data-list-key={`run:${run.id}`}
          aria-keyshortcuts={preview ? 'Space' : undefined} className="text-accent-text hover:underline" href={`/?run=${encodeURIComponent(run.id)}#runs`}
          onKeyDown={event => {
            if (!preview || event.key !== ' ' || event.altKey || event.metaKey || event.ctrlKey || event.shiftKey || event.nativeEvent.isComposing) return;
            event.preventDefault();
            if (!event.repeat) preview();
          }}>{name}</a>}</h3>
        {preview && <Tooltip label={<>Preview run <kbd>Space</kbd></>}>
          <Button variant="ghost" size="icon-sm" aria-label={`Preview run: ${name}`} aria-haspopup="dialog" onClick={preview}><Eye size={15} aria-hidden /></Button>
        </Tooltip>}
      </div>
      {run.errorMessage && <p className="whitespace-pre-wrap font-medium">{run.errorMessage}</p>}
      {context && <p className="text-xs text-secondary">{context}</p>}
      {services && <p className="text-xs text-secondary">{services}</p>}
      <div className="border-t border-separator pt-2.5 text-xs tabular-nums">{counts.join(' · ')}</div>
      {expanded && (build || ci?.jobUrl) && <div className="flex flex-wrap gap-2">
        {build && <>
          <a className={buttonVariants({ variant: 'outline', size: 'sm' })} href={`/?build=${build.id}#builds`}>Open Build</a>
          <a className={buttonVariants({ variant: 'outline', size: 'sm' })} href={`/?build=${build.id}#runs`}>Runs for This Build</a>
        </>}
        {ci?.jobUrl && /^https?:\/\//i.test(ci.jobUrl) && <a className={buttonVariants({ variant: 'outline', size: 'sm' })} href={ci.jobUrl} rel="noreferrer noopener" target="_blank">
          Open CI Job <ExternalLink size={12} aria-hidden />
        </a>}
      </div>}
    </article>
  );
}

function Suggestion({ yaml }: { yaml: string }) {
  const [label, setLabel] = useState('Copy Selector');
  async function copy() {
    try {
      await navigator.clipboard.writeText(yaml);
      setLabel('Copied');
    } catch {
      setLabel('Select the text to copy it');
    }
  }
  return <div className="mt-1 flex flex-wrap items-center gap-2">
    <pre className="min-w-0 flex-1 basis-40 select-text">{yaml}</pre>
    <Button variant="outline" size="sm" onClick={copy}>
      <ClipboardCopy size={12} aria-hidden /><span aria-live="polite">{label}</span>
    </Button>
  </div>;
}

function Screen({ preview, name }: Pick<RunFlow, 'preview' | 'name'>) {
  const [unavailable, setUnavailable] = useState(false);
  if (!preview) return null;
  if ('note' in preview || unavailable) return <p className="mt-2 text-xs text-secondary">
    {'note' in preview ? preview.note : 'The screenshot is no longer available.'}
  </p>;
  return <a href={preview.src} target="_blank" rel="noreferrer noopener"
    className="mt-3 inline-flex max-w-full flex-col items-start gap-1.5 rounded-md text-xs text-accent-text hover:underline">
    <img src={preview.src} alt={`${preview.label} for ${name}`} loading="lazy" decoding="async"
      className="max-h-52 max-w-full rounded-md border border-separator object-contain" onError={() => setUnavailable(true)} />
    <span className="flex items-center gap-1">{preview.label}<ExternalLink size={12} aria-hidden /></span>
  </a>;
}

function jumpToFailure(target: string) {
  const row = document.getElementById(target);
  if (!row) return;
  const details = row.closest('details');
  if (details) details.open = true;
  row.focus({ preventScroll: true });
  row.scrollIntoView({ block: 'center' });
}

function Timeline({ flow, failure, previous, next }: { flow: RunFlow; failure?: string | null; previous?: string; next?: string }) {
  const { steps = [], device, preview } = flow;
  const [expanded, setExpanded] = useState<boolean | null>(null);
  const subtitle = [flow.file, device?.deviceName || device?.deviceId, device?.platform,
    flow.durationMs != null && elapsed(flow.durationMs), flow.skipReason].filter(Boolean).join(' · ');
  return (
    <article id={`flow-${flow.idx}`} tabIndex={-1} className="fleet-card min-w-0 px-4 py-3 wrap-anywhere focus:ring-2 focus:ring-ring">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <h3 className="text-[13px] font-semibold">{flow.idx + 1}. {flow.name}</h3>
        <Outcome result={flow} />
      </div>
      {subtitle && <p className="mt-1 text-xs text-secondary">{subtitle}</p>}
      {flow.attempts && <div className="mt-3 text-xs">
        <ol aria-label="Attempts" className="flex flex-wrap gap-x-4 gap-y-1.5 tabular-nums">
          {flow.attempts.map((attempt, index) => <li key={index}>
            <span className="text-secondary">{index + 1}. </span>
            {attempt.outcome === 'passed' ? 'Passed' : attempt.outcome === 'environment' ? 'Environment problem' : `Failed at step ${attempt.steps}`}
            <span className="text-secondary"> · {elapsed(attempt.durationMs)}</span>
          </li>)}
        </ol>
        <p className="mt-2 text-secondary">{flow.flaky && 'Passed on retry but counted as failed. '}Showing the first failure.</p>
      </div>}
      {flow.failureMessage && <p className="mt-2 whitespace-pre-wrap font-medium">{flow.failureMessage}</p>}
      {flow.movie?.play && <Button variant="outline" size="sm" className="mt-2" onClick={flow.movie.play}>
        <Play size={12} aria-hidden />Play Video
      </Button>}
      {flow.movie?.note && <p className="mt-2 text-xs text-secondary">{flow.movie.note}</p>}
      {preview && <Screen preview={preview} name={flow.name} />}
      {steps.length > 0 && <details open={expanded ?? flow.status === 'failed'} className="mt-2"
        onToggle={event => setExpanded(event.currentTarget.open)}>
        <summary className="text-xs font-medium text-accent-text">{steps.length} {steps.length === 1 ? 'step' : 'steps'}</summary>
        <ol>{steps.map((step, index) => <li key={index} id={`flow-${flow.idx}-step-${index}`} tabIndex={-1} className="rounded-md focus:ring-2 focus:ring-ring">
          <div>
            <div className="flex flex-wrap items-center justify-between gap-1.5"><span className="font-medium">{step.name}</span><Outcome result={step} /></div>
            <p className="mt-1 text-xs text-secondary">{[elapsed(step.durationMs), step.evidence, step.reachNote].filter(Boolean).join(' · ')}</p>
            {step.message && <p className="mt-2 whitespace-pre-wrap">{step.message}</p>}
            {step.suggestions?.length ? <div className="mt-3"><h4 className="text-xs font-semibold">Selectors to review</h4>
              {step.suggestions.map((suggestion, position) => <Suggestion key={`${position}:${suggestion.yaml}`} yaml={suggestion.yaml} />)}
            </div> : null}
          </div>
        </li>)}</ol>
      </details>}
      {(failure || previous || next) && <div className="mt-3 flex flex-wrap items-center gap-2">
        {failure && <CopyLink kind="failure" name={`${flow.idx + 1}. ${flow.name}`} url={new URL(failure, location.origin).href} />}
        {previous && <Button variant="outline" size="sm" onClick={() => jumpToFailure(previous)}>Previous failure</Button>}
        {next && <Button variant="outline" size="sm" onClick={() => jumpToFailure(next)}>Next failure</Button>}
      </div>}
    </article>
  );
}

function Details({ run }: { run: RunDetails }) {
  const [failuresOnly, setFailuresOnly] = useState(false);
  const opened = useRef(false);
  useLayoutEffect(() => {
    if (opened.current) return;
    const target = linkedRunTarget(run, location.search);
    if (!target) return;
    opened.current = true;
    if (document.activeElement === document.body && !document.querySelector('dialog[open], [role="menu"]')) jumpToFailure(target);
  }, [run]);
  const failures = reviewFailures(run.flows);
  const positions = new Map(failures.map((failure, index) => [failure.flow, index]));
  const flows = failuresOnly && failures.length ? run.flows.filter(flow => positions.has(flow.idx)) : run.flows;
  return <div className="flex flex-col gap-3">
    <Summary run={run} expanded />
    {failures.length > 0 && <div role="group" aria-label="Jump to first failure by cause" className="flex flex-wrap items-center gap-2">
      <span className="text-xs text-secondary">Jump to</span>
      {(['product', 'environment', 'unknown'] as const).map(cause => {
        const matches = failures.filter(item => item.cause === cause);
        if (!matches.length) return null;
        const label = { product: 'Product', environment: 'Environment', unknown: 'Unclassified' }[cause];
        return <Button key={cause} variant="outline" size="sm" title={matches[0].label}
          onClick={() => jumpToFailure(matches[0].target)}>{label} <span className="text-secondary tabular-nums">{matches.length}</span></Button>;
      })}
    </div>}
    {!!run.live?.length && <div className="fleet-card divide-y divide-separator px-4">
      {run.live.map(device => <div key={device.href} className="flex items-center gap-3 py-3">
        <Smartphone size={18} className="shrink-0 text-secondary" aria-hidden />
        <div className="min-w-0 flex-1 wrap-anywhere">
          <div className="font-medium">{device.name}</div>
          <div className="text-xs text-secondary">{device.flow ? `Running ${device.flow}` : 'Waiting for a flow'}</div>
        </div>
        <a className={buttonVariants({ variant: 'outline', size: 'sm' })} href={device.href} aria-label={`Watch ${device.name}`} target="_blank" rel="noopener noreferrer">
          <Eye size={13} aria-hidden /> Watch
        </a>
      </div>)}
    </div>}
    {run.deviceReset?.devices.map((device, index) => {
      const done = device.runReset.done.join(', ');
      const failed = device.runReset.failed.join(', ');
      return <p key={index} className="text-xs text-secondary wrap-anywhere">
        {[device.deviceName || device.deviceId, device.cold && 'Cold start', done && `Reset: ${done}`, failed && `Failed: ${failed}`].filter(Boolean).join(' · ')}
      </p>;
    })}
    <div className="mt-2 flex items-center justify-between gap-2">
      <h2 className="text-base font-semibold">Flows</h2>
      {failures.length > 0 && <div className="flex items-center gap-2 text-xs">Failures only
        <Switch aria-label="Failures only" checked={failuresOnly} onCheckedChange={setFailuresOnly} />
      </div>}
    </div>
    {flows.map(flow => {
      const position = positions.get(flow.idx);
      return <Timeline key={flow.idx} flow={flow}
        failure={position === undefined ? undefined : runLink(run.id, flow.idx, firstFailedStep(flow))}
        previous={position === undefined ? undefined : failures[position - 1]?.target}
        next={position === undefined ? undefined : failures[position + 1]?.target} />;
    })}
  </div>;
}

function PreviewFlows({ id, load }: { id: string; load: NonNullable<RunList['preview']> }) {
  const [flows, setFlows] = useState<RunFlow[] | null>(null);
  const [error, setError] = useState('');
  const [attempt, retry] = useState(0);
  useEffect(() => {
    const request = new AbortController();
    load(id, request.signal).then(result => {
      if (!request.signal.aborted) { setFlows(result.flows); setError(''); }
    }).catch(reason => {
      if (!request.signal.aborted) setError(reason instanceof Error ? reason.message : 'Unable to load flows.');
    });
    return () => request.abort();
  }, [id, load, attempt]);
  if (error) return <div role="alert" className="flex items-center justify-between gap-3 p-4">{error}
    <Button variant="outline" size="sm" onClick={() => { setError(''); retry(value => value + 1); }}>Retry</Button>
  </div>;
  if (!flows?.length) return <p role="status" className="p-4 text-secondary">{flows ? 'No flows reported yet.' : 'Loading flows…'}</p>;
  return <ol className="divide-y divide-separator">{flows.map(flow => {
    const index = firstFailedStep(flow);
    const step = index === undefined ? undefined : flow.steps?.[index];
    const href = runLink(id, flow.idx, index);
    const message = step?.message || flow.failureMessage || flow.skipReason;
    return <li key={flow.idx} className="flex flex-wrap items-start gap-2 px-2 py-3">
      <div className="min-w-36 flex-1 wrap-anywhere">
        {href ? <a className="font-medium hover:underline" href={href}>{flow.name}</a> : flow.name}
        {step && index !== undefined && <p className="mt-1 text-xs text-secondary">Step {index + 1} · {step.name}</p>}
        {message && <p className="mt-1 line-clamp-3 whitespace-pre-wrap text-xs">{message}</p>}
      </div>
      <Outcome result={flow} />
    </li>;
  })}</ol>;
}

function RunPreview({ results, index, select, close }: {
  results: RunList; index: number; select: (id: string) => void; close: () => void;
}) {
  const enabled = useContext(FilterShortcuts);
  const dialog = useRef<HTMLDialogElement>(null);
  const heading = useRef<HTMLHeadingElement>(null);
  const run = results.items[index];
  const url = `/?run=${encodeURIComponent(run.id)}#runs`;
  useLayoutEffect(() => {
    const popup = dialog.current!;
    popup.showModal();
    return () => popup.close();
  }, []);
  useLayoutEffect(() => { heading.current?.focus({ preventScroll: true }); }, [run.id]);
  function move(offset: number) {
    const target = results.items[index + offset];
    if (target) select(target.id);
  }
  return <dialog ref={dialog} aria-labelledby="preview-run-title" className="w-[min(580px,94vw)] border border-border p-0 text-[13px] text-foreground"
    onCancel={event => { event.preventDefault(); close(); }} onClick={event => { if (event.target === event.currentTarget) close(); }}
    onKeyDown={event => {
      const action = listMove(event.nativeEvent, false, enabled);
      if (action === 'next' || action === 'previous') {
        event.preventDefault();
        move(action === 'next' ? 1 : -1);
      } else if (event.target === heading.current && !event.nativeEvent.isComposing && !event.altKey && !event.ctrlKey && !event.metaKey && !event.shiftKey) {
        if (event.key === ' ') { event.preventDefault(); if (!event.repeat) close(); }
        if (event.key === 'Enter') { event.preventDefault(); location.assign(url); }
      }
    }}>
    <div className="flex max-h-[min(80dvh,720px)] flex-col">
      <div className="flex items-center gap-1 border-b border-border px-3 py-2">
        <h2 id="preview-run-title" ref={heading} tabIndex={-1} className="flex-1 font-medium outline-none" aria-live="polite">
          Run preview <span className="ml-1 text-xs text-muted-foreground tabular-nums">{index + 1} of {results.items.length}</span>
        </h2>
        <Button variant="ghost" size="icon-sm" aria-label="Previous run" disabled={!index} onClick={() => move(-1)}><ChevronUp size={16} /></Button>
        <Button variant="ghost" size="icon-sm" aria-label="Next run" disabled={index === results.items.length - 1} onClick={() => move(1)}><ChevronDown size={16} /></Button>
        <Button variant="ghost" size="icon-sm" aria-label="Close preview" onClick={close}><X size={15} /></Button>
      </div>
      <div key={run.id} className="overflow-y-auto overscroll-contain p-3">
        <Summary run={run} expanded />
        {results.preview && <PreviewFlows id={run.id} load={results.preview} />}
      </div>
      <footer className="flex items-center justify-between gap-2 border-t border-border px-4 py-2">
        <span className="text-xs text-secondary">↑ ↓ Switch run</span>
        <a className={buttonVariants({ size: 'sm' })} href={url}>Open Run <kbd>↵</kbd></a>
      </footer>
    </div>
  </dialog>;
}

function Listing({ results }: { results: RunList }) {
  const [selected, select] = useState<string | null>(null);
  const index = results.items.findIndex(run => run.id === selected);
  const restore = useRef<string | null>(null);
  useLayoutEffect(() => {
    if (!restore.current) return;
    const row = Array.from(document.querySelectorAll<HTMLElement>('[data-list-key]')).find(item => item.dataset.listKey === restore.current);
    restore.current = null;
    row?.focus({ preventScroll: true });
    row?.closest('article')?.scrollIntoView({ block: 'nearest' });
  }, [selected]);
  if (selected && index < 0) select(null);
  return <div className="flex flex-col gap-3">
    {results.items.map(run => <Summary key={run.id} run={run} preview={results.preview && (() => select(run.id))} />)}
    {index >= 0 && results.preview && <RunPreview results={results} index={index} select={select}
      close={() => { restore.current = `run:${selected}`; select(null); }} />}
    {!results.items.length && <div className="fleet-card flex flex-col items-center gap-2 p-7 text-center text-secondary">
      <ListChecks size={26} aria-hidden />
      <h3 className="text-sm font-medium text-foreground">No runs found</h3>
      <p>Change the filters or record a run from the command line.</p>
    </div>}
    <div className="flex gap-2">
      {results.newer && <a className={buttonVariants({ variant: 'outline', size: 'sm' })} href={results.newer}>Newer</a>}
      {results.older && <a className={buttonVariants({ variant: 'outline', size: 'sm' })} href={results.older}>Older</a>}
    </div>
  </div>;
}

export const Runs = memo(function Runs({ results }: { results: RunResults | null }) {
  if (!results) return null;
  return 'run' in results ? <Details key={results.run.id} run={results.run} /> : <Listing results={results} />;
});
