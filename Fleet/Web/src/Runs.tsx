import { useNoAnswerCleared } from './hubHooks.ts';
import { Button, buttonVariants } from './components/ui/button.tsx';
import { Switch } from './components/ui/switch.tsx';
import { Badge } from './components/ui/badge.tsx';
import { Box, ChevronRight, CircleCheck, CircleDashed, CircleX, ClipboardCopy, Clock3, Download, ExternalLink, Eye, GitBranch, GitCommitHorizontal, ListChecks, LoaderCircle, Play, TriangleAlert } from 'lucide-react';
import { DeviceGlyphShape } from '../../../Packages/TetherWebShared/DeviceGlyph.tsx';
import { memo, useContext, useEffect, useEffectEvent, useLayoutEffect, useRef, useState } from 'react';
import { createPortal, flushSync } from 'react-dom';
import { Choice, FilterShortcuts } from './Filters.tsx';
import { listMove } from './listKeys.ts';
import { PreviewDialog, usePreviewSelection } from './PreviewDialog.tsx';
import { Tooltip } from './components/ui/tooltip.tsx';
import { CopyLink } from './CopyLink.tsx';
import { adjacentFailure, elapsed, expectationEdit, failureCause, failureLinkLabel, failureReview, firstFailedStep, linkedRunTarget, outcomeLabel, previewGroups, previewStep, requestedServices, runDuration, runFailureLinks, runLink, runSearchLink, selectorPatchLink, selectorReviews } from './dashboard.ts';
import type { FailedExpectation, RunDetails, RunFlow, RunList, RunResults, RunSummary, SelectorSuggestion } from './dashboard.ts';
import type { Review } from './selectorReview.ts';

function Outcome({ result }: { result: Pick<RunSummary, 'status' | 'failureKind' | 'flaky'> }) {
  const cause = failureCause(result);
  const label = outcomeLabel(result);
  const state = cause === 'product' ? 'failed' : cause ?? result.status;
  const Symbol = state === 'environment' || state === 'flaky' ? TriangleAlert : state === 'failed' ? CircleX
    : state === 'passed' ? CircleCheck : state === 'running' ? LoaderCircle : CircleDashed;
  return (
    <Badge className="fleet-outcome" data-state={state}>
      <Symbol size={14} strokeWidth={2} aria-hidden />{label}
    </Badge>
  );
}

function runSource(run: RunSummary) {
  return run.isCi ? run.ci?.provider || 'CI' : 'Local';
}

function runElapsed(run: RunSummary) {
  if (run.finishedAt == null) return null;
  return run.finishedAt === run.createdAt ? '<1 s' : elapsed((run.finishedAt - run.createdAt) * 1000);
}

function flowStats(run: RunSummary, flows?: RunFlow[]) {
  const running = flows?.filter(flow => flow.status === 'running').length;
  return [
    running && `${running} running`, run.passed && `${run.passed} passed`,
    run.failed && `${run.failed} failed${run.flakyCount ? ` (${run.flakyCount} flaky)` : ''}`,
    run.skipped && `${run.skipped} skipped`,
  ].filter(Boolean);
}

function RunRevision({ ci }: Pick<RunSummary, 'ci'>) {
  return <>
    {ci?.branch && <a aria-label={`Search runs for branch ${ci.branch}`} href={runSearchLink(ci.branch)}>
      <GitBranch size={14} aria-hidden />{ci.branch}
    </a>}
    {ci?.commit && <a className="font-mono" aria-label={`Search runs for commit ${ci.commit}`} href={runSearchLink(ci.commit)}>
      <GitCommitHorizontal size={15} aria-hidden />{ci.commit.slice(0, 10)}
    </a>}
  </>;
}

function Summary({ run, preview }: { run: RunSummary; preview?: () => void }) {
  const { build, ci } = run;
  const patch = selectorPatchLink(run);
  const services = requestedServices(run.serviceTier, false);
  const source = runSource(run);
  const started = new Date(run.createdAt * 1000);
  const title = [build?.appName || `${source} run`, build?.versionName, build?.buildNumber && `(${build.buildNumber})`].filter(Boolean).join(' ');
  const name = `${title} · ${started.toLocaleString()}`;
  const links = runFailureLinks(run);
  const counts = [`${run.total} ${run.total === 1 ? 'flow' : 'flows'}`, ...flowStats(run), runElapsed(run)].filter(Boolean);
  return (
    <article className="fleet-run-row wrap-anywhere">
      <div className="min-w-0">
        <h3 className="text-sm font-medium">
          <a data-list-item="main" data-list-key={`run:${run.id}`} aria-label={name}
            aria-keyshortcuts={preview ? 'Space' : undefined} className="fleet-inline-link text-accent-text hover:underline" href={`/?run=${encodeURIComponent(run.id)}#runs`}
            onKeyDown={event => {
              if (!preview || event.key !== ' ' || event.altKey || event.metaKey || event.ctrlKey || event.shiftKey || event.nativeEvent.isComposing) return;
              event.preventDefault();
              if (!event.repeat) preview();
            }}>{title}</a>
        </h3>
        <p className="mt-1 text-xs text-secondary" title={started.toLocaleString()}>
          {[build?.appName && source, run.createdBy, started.toLocaleString(undefined, { dateStyle: 'medium', timeStyle: 'short' })].filter(Boolean).join(' · ')}
        </p>
        {(ci?.branch || ci?.commit || services) && <div className="run-origin">
          <RunRevision ci={ci} />
          {services && <span>{services}</span>}
        </div>}
        {run.errorMessage && <p className="mt-1 whitespace-pre-wrap text-error">{run.errorMessage}</p>}
      </div>
      <div className="run-stats">
        <Outcome result={run} />
        <span className="tabular-nums">{counts.join(' · ')}</span>
        {(patch || !!links.length) && <div className="flex flex-wrap gap-x-3 gap-y-1">
          {patch && <a href={patch} className="fleet-inline-link font-medium text-accent-text hover:underline">Review selector patch</a>}
          {links.map(link => <a key={link.cause} href={link.href} className="fleet-outcome fleet-inline-link font-medium hover:underline"
            data-state={link.cause === 'product' ? 'failed' : link.cause}
            aria-label={failureLinkLabel(link)}>
            {link.label} {link.count}
          </a>)}
        </div>}
      </div>
      {preview && <Tooltip label={<>Preview run <kbd>Space</kbd></>}>
        <Button variant="ghost" size="icon-sm" aria-label={`Preview run: ${name}`} aria-haspopup="dialog" onClick={preview}><Eye size={15} aria-hidden /></Button>
      </Tooltip>}
    </article>
  );
}

function RunHeading({ run }: { run: RunSummary & Pick<RunDetails, 'live'> }) {
  const { build, ci } = run;
  const source = runSource(run);
  const started = new Date(run.createdAt * 1000);
  const version = [build?.versionName, build?.buildNumber && `(${build.buildNumber})`].filter(Boolean).join(' ');
  return <div className="run-heading">
    <div className="min-w-0 wrap-anywhere">
      <div className="flex flex-wrap items-center gap-x-3 gap-y-1">
        <h2 className="text-sm font-semibold">{build?.appName || `${source} run`}
          {version && <span className="ml-2 text-xs font-normal text-secondary">{version}</span>}
        </h2>
        <Outcome result={run} />
      </div>
      <div className="run-origin">
        <RunRevision ci={ci} />
        <time dateTime={Number.isFinite(started.getTime()) ? started.toISOString() : undefined} title={started.toLocaleString()}>
          <Clock3 size={13} aria-hidden />{started.toLocaleString(undefined, { dateStyle: 'medium', timeStyle: 'short' })}
        </time>
      </div>
      {run.errorMessage && <p className="mt-2 whitespace-pre-wrap text-error">{run.errorMessage}</p>}
    </div>
    {!!run.live?.length && <div className="run-watch">
      {run.live.map(device => <div key={device.href} className="flex min-w-0 items-center gap-2.5">
        <div className="fleet-device-tile shrink-0" data-state="booted">
          <DeviceGlyphShape kind={/ipad|tablet/i.test(device.name) ? 'tablet' : device.platform === 'android' ? 'android' : 'phone'} />
        </div>
        <div className="min-w-0 flex-1 wrap-anywhere">
          <div className="font-medium">{device.name}</div>
          <div className="text-xs text-secondary">{device.flow || 'Waiting for a flow'}</div>
        </div>
        <a className={buttonVariants({ size: 'sm' })} href={device.href} aria-label={`Watch ${device.name}`} target="_blank" rel="noopener noreferrer">
          <Eye size={14} aria-hidden />Watch
        </a>
      </div>)}
    </div>}
  </div>;
}

function RunLinks({ run: { build, ci } }: { run: RunSummary }) {
  if (!build && !ci?.jobUrl) return null;
  return <div className="run-links">
    {build && <>
      <a href={`/?build=${build.id}#builds`}><Box size={14} aria-hidden />Open Build</a>
      <a href={`/?build=${build.id}#runs`}><ListChecks size={14} aria-hidden />Runs for This Build</a>
    </>}
    {ci?.jobUrl && /^https?:\/\//i.test(ci.jobUrl) && <a href={ci.jobUrl} rel="noreferrer noopener" target="_blank">
      <ExternalLink size={14} aria-hidden />Open CI Job
    </a>}
  </div>;
}

function FlowCounts({ run, flows, visible }: { run: RunSummary; flows?: RunFlow[]; visible?: number }) {
  const counts = flowStats(run, flows);
  return <>
    <h2 className="flex items-baseline gap-2 text-sm font-semibold">Flows
      <span role="status" className="rounded-md bg-muted px-2 text-xs font-normal text-secondary tabular-nums">
        {visible !== undefined && flows ? `${visible} of ${flows.length}` : run.total}
      </span>
    </h2>
    {!!counts.length && <span className="text-xs text-secondary tabular-nums">{counts.join(' · ')}</span>}
  </>;
}

function RunInfo({ run }: { run: RunDetails }) {
  const { serviceTier, deviceReset } = run;
  return <aside className="run-info" aria-label="Run information">
    <h3>Run information</h3>
    <dl>
      <dt>Source</dt><dd>{runSource(run)}</dd>
      {run.createdBy && <><dt>Requested by</dt><dd>{run.createdBy}</dd></>}
      {run.finishedAt != null && <><dt>Duration</dt><dd>{runElapsed(run)}</dd></>}
    </dl>
    <RunLinks run={run} />
    {(serviceTier || !!deviceReset?.devices.length) && <>
      <h3>Environment</h3>
      {serviceTier && <dl>
        <dt>Services</dt><dd>{serviceTier.name}</dd>
        {!!serviceTier.keep.length && <><dt>Keep</dt><dd>{serviceTier.keep.join(', ')}</dd></>}
      </dl>}
      {deviceReset?.devices.map((device, index) => <div key={index} className="run-setup">
        <div className="font-medium">{device.deviceName || device.deviceId}{device.cold && <span className="font-normal text-secondary"> · Cold start</span>}</div>
        {!!device.runReset.done.length && <p className="text-secondary">Reset: {device.runReset.done.join(', ')}</p>}
        {!!device.runReset.failed.length && <p className="text-error">Reset failed: {device.runReset.failed.join(', ')}</p>}
      </div>)}
    </>}
  </aside>;
}

function Snippet({ text, action, filename, description }: { text: string; action: string; filename?: string; description?: string }) {
  const [label, setLabel] = useState(action);
  async function copy() {
    try {
      await navigator.clipboard.writeText(text);
      setLabel('Copied');
    } catch {
      setLabel('Select the text to copy it');
    }
  }
  return <div className="mt-1 flex flex-wrap items-center gap-2">
    <pre className="min-w-0 flex-1 basis-40 select-text">{text}</pre>
    <Button variant="outline" size="sm" onClick={copy} aria-label={description ? `${label} · ${description}` : undefined}>
      <ClipboardCopy size={12} aria-hidden /><span aria-live="polite">{label}</span>
    </Button>
    {filename && <a download={filename} href={`data:application/json;charset=utf-8,${encodeURIComponent(text)}`}
      aria-label={`Download ${filename}`} className={buttonVariants({ variant: 'outline', size: 'sm' })}>
      <Download size={12} aria-hidden />Download
    </a>}
  </div>;
}

function ReviewCheck({ steps, check }: { steps: ReviewTarget['steps']; check: FailedExpectation }) {
  const step = steps.length;
  const [open, setOpen] = useState(false);
  const [operation, setOperation] = useState<'ignore-numbers' | 'remove'>(check.numeric ? 'ignore-numbers' : 'remove');
  const remove = expectationEdit(step, check, 'remove');
  const relax = expectationEdit(step, check, 'ignore-numbers');
  if (!remove) return null;
  const position = `Step ${step}, ${check.group} #${check.entry}`;
  const reason = check.group === 'appear'
    ? check.before ? 'Already visible' : 'Did not appear'
    : check.before ? 'Already absent' : 'Did not go away';
  return <details className="mt-2 text-xs" onToggle={event => setOpen(event.currentTarget.open)}>
    <summary className="cursor-pointer font-medium">{reason} · <code className="whitespace-nowrap">{check.group} #{check.entry}</code>{' '}
      <span className="whitespace-nowrap text-accent-text">Review edit</span>
    </summary>
    {check.before && <p className="mt-2 text-warning">No touch was sent. Check the starting screen first.</p>}
    {relax ? <Choice className="mt-3" ariaLabel={`Edit · ${position}`} value={operation}
      options={[{ value: 'ignore-numbers', label: 'Ignore numbers' }, { value: 'remove', label: 'Remove check' }]}
      onValueChange={value => setOperation(value === 'remove' ? 'remove' : 'ignore-numbers')} />
      : <h5 className="mt-3 font-medium">Remove check</h5>}
    <p className="mt-1 text-secondary">{operation === 'remove'
      ? 'Removing the last check leaves this touch without an expected change.'
      : 'Keep the surrounding text. Use only if the value is unimportant.'}</p>
    {open && <CompareFlow key={JSON.stringify([check, steps.map(item => item.name)])}
      steps={steps} check={check} operation={operation} />}
    <details className="mt-2">
      <summary className="cursor-pointer text-secondary">CLI command</summary>
      <p className="my-1 text-secondary">Replace <code>original.yaml</code> with the original revision, then review the diff and replay the copy.</p>
      <Snippet key={operation} text={operation === 'ignore-numbers' && relax ? relax : remove} action="Copy command"
        description={`${operation === 'remove' ? 'Remove check' : 'Ignore numbers'} · ${position}`} />
    </details>
  </details>;
}

type ReviewTarget = { steps: NonNullable<RunFlow['steps']> } & (
  { patch: NonNullable<SelectorSuggestion['patch']> } |
  { check: FailedExpectation; operation: 'remove' | 'ignore-numbers' }
);

function CompareFlow(target: ReviewTarget) {
  const { steps } = target;
  const index = steps.length - 1;
  const action = steps[index].name;
  const input = useRef<HTMLInputElement>(null);
  const choose = useRef<HTMLButtonElement>(null);
  const [reviews, setReviews] = useState<{ primary: Review; relaxed?: Review } | 'reading' | null>(null);
  const result = !reviews || reviews === 'reading' ? reviews
    : 'operation' in target && target.operation === 'ignore-numbers' && reviews.relaxed ? reviews.relaxed : reviews.primary;
  const [download, setDownload] = useState<{ result: Review; url: string } | null>(null);
  useEffect(() => {
    if (!result || result === 'reading' || 'error' in result) {
      setDownload(null);
      return;
    }
    const url = URL.createObjectURL(new Blob([result.copy], { type: 'application/yaml' }));
    setDownload({ result, url });
    return () => URL.revokeObjectURL(url);
  }, [result]);

  async function compare(file: File) {
    if (file.size > 1_048_576) {
      setReviews({ primary: { error: 'Choose a YAML flow up to 1 MiB.' } });
      return;
    }
    setReviews('reading');
    try {
      const { reviewSelector, reviewExpectation } = await import('./selectorReview.ts');
      const bytes = await file.arrayBuffer();
      const actions = steps.map(step => step.name);
      if ('patch' in target) setReviews({ primary: await reviewSelector(bytes, target.patch, actions) });
      else setReviews({
        primary: reviewExpectation(bytes, target.check, 'remove', actions),
        relaxed: target.check.numeric ? reviewExpectation(bytes, target.check, 'ignore-numbers', actions) : undefined,
      });
    } catch {
      setReviews({ primary: { error: 'Could not open the flow. Try again or check the patch with the CLI.' } });
    }
  }

  return <div className="mt-2 space-y-2 text-xs">
    <p className="text-secondary">Choose the original YAML to compare step {index + 1}. The file stays in this tab.</p>
    <input hidden type="file" accept=".yaml,.yml" ref={input} onChange={event => {
      const file = event.target.files?.[0];
      event.target.value = '';
      if (file) void compare(file);
    }} />
    <div className="flex flex-wrap gap-2">
      <Button ref={choose} size="sm" variant="outline" aria-disabled={result === 'reading'}
        onClick={() => { if (result !== 'reading') input.current?.click(); }}>
        {result === 'reading' ? 'Reading…' : result ? 'Choose another flow' : 'Compare with local flow'}
      </Button>
      {result && result !== 'reading' && <Button size="sm" variant="ghost" onClick={() => {
        setReviews(null);
        choose.current?.focus();
      }}>Clear</Button>}
    </div>
    <div role="status">
      {result && result !== 'reading' && ('error' in result ? <p className="text-warning">{result.error}</p> : <>
        <p className="mb-1 font-medium">Step {index + 1} · {action} · Line {result.line}</p>
        <div className="overflow-hidden rounded-md border border-border font-mono select-text">
          {([['−', 'Original', result.before], ['+', 'Proposed', result.after]] as const).map(([sign, title, value]) =>
            <div key={sign} className={sign === '+' ? 'flex gap-2 bg-emerald-500/10 p-2' : 'flex gap-2 bg-red-500/10 p-2'}>
              <span aria-hidden>{sign}</span><span className="sr-only">{title} YAML</span>
              <code className="min-w-0 whitespace-pre-wrap wrap-anywhere">{value}</code>
            </div>)}
        </div>
        <p className="my-2 text-secondary">{'patch' in target ? 'Verify this is the intended control.' : 'Verify this is the intended check.'} The copy contains the entire flow. Check it with <code>tether-fleet flow check review.yaml</code> before replay.</p>
        {download?.result === result && <a href={download.url} download="review.yaml" className={buttonVariants({ size: 'sm' })}>
          <Download size={12} aria-hidden />Download YAML copy
        </a>}
      </>)}
    </div>
  </div>;
}

function Selectors({ steps, index, preview }: { steps: ReviewTarget['steps']; index: number; preview?: string }) {
  const [open, setOpen] = useState(false);
  const suggestions = selectorReviews(steps, index);
  if (!suggestions.length) return null;
  const items = () => suggestions.map((suggestion, position) =>
    <Suggestion key={`${position}:${suggestion.yaml}`} {...suggestion} position={position} steps={steps} />);
  if (preview !== undefined) {
    const label = suggestions.length === 1 ? 'Review selector' : `Review ${suggestions.length} selectors`;
    return <details onToggle={event => setOpen(event.currentTarget.open)}>
      <summary className="cursor-pointer text-xs font-medium text-accent-text" aria-label={`${label} · ${preview}`}>{label}</summary>
      {open && items()}
    </details>;
  }
  return <div className="mt-3"><h4 className="text-xs font-semibold">Selectors to review</h4>{items()}</div>;
}

function Suggestion({ yaml, patch, position, steps }: SelectorSuggestion & { position: number; steps: ReviewTarget['steps'] }) {
  const [open, setOpen] = useState(false);
  return <div className="py-1">
    <Snippet text={yaml} action="Copy Selector" description={`Suggestion ${position + 1}`} />
    {patch?.[0] && <details className="mt-1" onToggle={event => setOpen(event.currentTarget.open)}>
      <summary className="cursor-pointer text-xs text-accent-text">Review patch<span className="sr-only"> for suggestion {position + 1}</span> · <code>{patch[0].path}</code></summary>
      {!Object.hasOwn(patch[0], 'sourceSha256') && <p className="text-warning">This patch has no file revision. Check the original flow and review the target before using the copy.</p>}
      {open && <CompareFlow key={JSON.stringify([patch, steps.map(step => step.name)])} patch={patch} steps={steps} />}
      <details className="mt-2 text-xs">
        <summary className="text-secondary">JSON patch and CLI command</summary>
        <Snippet text={JSON.stringify(patch, null, 2)} action="Copy Patch" description={`Suggestion ${position + 1}`} filename={`selector-${position + 1}.patch.json`} />
        <Snippet text={`tether-fleet flow check original.yaml --selector-patch selector-${position + 1}.patch.json --write-copy review.yaml`} action="Copy command" />
      </details>
    </details>}
  </div>;
}

function Screen({ preview, name }: Pick<RunFlow, 'preview' | 'name'>) {
  const [unavailable, setUnavailable] = useState(false);
  if (!preview) return null;
  if ('note' in preview || unavailable) return <p className="mt-2 text-xs text-secondary">
    {'note' in preview ? preview.note : 'The screenshot is no longer available.'}
  </p>;
  return <a href={preview.src} target="_blank" rel="noreferrer noopener"
    className="run-screen">
    <img src={preview.src} alt={`${preview.label} for ${name}`} loading="lazy" decoding="async"
      className="max-h-40 max-w-full rounded-md border border-separator object-contain" onError={() => setUnavailable(true)} />
    <span className="flex items-center gap-1">{preview.label}<ExternalLink size={12} aria-hidden /></span>
  </a>;
}

function jumpToFailure(target: string) {
  const row = document.getElementById(target);
  if (!row) return;
  const details = row.closest('details') ?? row.querySelector('details');
  if (details) details.open = true;
  row.focus({ preventScroll: true });
  row.scrollIntoView({ block: 'center' });
}

function Timeline({ flow, failure, previous, next }: { flow: RunFlow; failure?: string | null; previous?: string; next?: string }) {
  const { steps = [], device, preview } = flow;
  const shortcuts = useContext(FilterShortcuts);
  const play = flow.movie?.play;
  const [expanded, setExpanded] = useState<boolean | null>(null);
  const platform = device?.platform === 'ios' ? 'iOS' : device?.platform === 'android' ? 'Android' : device?.platform;
  const subtitle = [flow.file, device?.deviceName || device?.deviceId, platform, flow.skipReason,
    steps.length > 0 && `${steps.length} ${steps.length === 1 ? 'step' : 'steps'}`].filter(Boolean).join(' · ');
  const hasContent = !!(steps.length || flow.failureMessage || flow.attempts?.length || play || flow.movie?.note || preview || failure);
  const heading = <h3 className="run-flow-heading">
    {hasContent && <ChevronRight className="run-chevron" size={14} aria-hidden />}
    <span className="run-flow-title">
      <span className="font-medium">{flow.idx + 1}. {flow.name}</span>
      {subtitle && <span className="block text-xs font-normal text-secondary">{subtitle}</span>}
    </span>
    <Outcome result={flow} />
    <span className="text-xs font-normal text-secondary tabular-nums">{runDuration(flow)}</span>
  </h3>;
  return <article id={`flow-${flow.idx}`} data-run-flow={flow.idx} tabIndex={-1} className="run-flow">
    {!hasContent ? heading : <details open={expanded ?? (flow.status === 'running' || flow.status === 'failed' || !!flow.failureMessage || !!failure)}
      onToggle={event => setExpanded(event.currentTarget.open)}>
      <summary>{heading}</summary>
      <div className="run-flow-body">
        {flow.attempts && <div className="mb-2 text-xs">
          <ol aria-label="Attempts" className="movie-attempts flex flex-wrap gap-x-4 gap-y-1.5 tabular-nums">
            {flow.attempts.map((attempt, index) => <li key={index}>
              <span className="text-secondary">Attempt {index + 1} · </span>
              {attempt.outcome === 'passed' ? 'Passed' : attempt.outcome === 'environment' ? 'Environment problem' : `Failed at step ${attempt.steps}`}
              <span className="text-secondary"> · {elapsed(attempt.durationMs)}</span>
              {play && attempt.steps > 0 && <Tooltip label={`View attempt ${index + 1} in video`}>
                <Button size="icon-sm" variant="ghost" aria-label={`View attempt ${index + 1} in video`}
                  onClick={() => play({ attempt: index, step: 0 }, shortcuts)}><Play size={12} aria-hidden /></Button>
              </Tooltip>}
            </li>)}
          </ol>
          <p className="mt-2 text-secondary">{flow.flaky && 'Passed on retry but counted as failed. '}Showing the first failure.</p>
        </div>}
        {flow.failureMessage && !steps.some(step => step.message === flow.failureMessage) &&
          <p className="mb-2 whitespace-pre-wrap font-medium">{flow.failureMessage}</p>}
        <div className="run-evidence">
          {steps.length > 0 && <ol className="run-steps" aria-label={`Steps for ${flow.name}`}>{steps.map((step, index) =>
            <li key={index} id={`flow-${flow.idx}-step-${index}`} tabIndex={-1} data-step-status={step.status}
              onKeyDown={event => {
                if (play && event.target === event.currentTarget && event.key === 'Enter' && !event.repeat && !event.nativeEvent.isComposing
                  && !event.altKey && !event.shiftKey && !event.ctrlKey && !event.metaKey) {
                  event.preventDefault();
                  play({ attempt: 0, step: index }, shortcuts);
                }
              }}>
              <div>
                <div className="run-step-heading">
                  <span className="mr-auto min-w-0 font-medium">{step.name}</span>
                  {play && <Button variant="ghost" size={step.status === 'failed' ? 'sm' : 'icon-sm'}
                    title={`View step ${index + 1} in video`} aria-label={`View step ${index + 1} in video · ${step.name}`}
                    onClick={() => play({ attempt: 0, step: index }, shortcuts)}>
                    <Play size={12} aria-hidden />{step.status === 'failed' && 'View in video'}
                  </Button>}
                  <Outcome result={step} />
                  <span className="run-duration">{runDuration(step)}</span>
                </div>
                {(step.evidence || step.reachNote) && <p className="text-xs text-secondary">{[step.evidence, step.reachNote].filter(Boolean).join(' · ')}</p>}
                {step.message && <p className="mt-1 whitespace-pre-wrap">{step.message}</p>}
                {step.checkNotes?.map((note, position) =>
                  <p key={position} className="mt-1 text-xs wrap-anywhere">{note}</p>)}
                {step.status === 'failed' && step.expectations?.map(check =>
                  <ReviewCheck key={`${check.group}:${check.entry}:${check.numeric}`} steps={steps.slice(0, index + 1)} check={check} />)}
                {!!step.suggestions?.length && <Selectors steps={steps} index={index} />}
              </div>
            </li>)}
          </ol>}
          {preview && <Screen preview={preview} name={flow.name} />}
        </div>
        {(play || flow.movie?.note || failure || previous || next) && <div className="run-tools">
          {play && <Button variant="outline" size="sm" onClick={() => play(undefined, shortcuts)}>
            <Play size={12} aria-hidden />Play Video
          </Button>}
          {flow.movie?.note && <p className="text-xs text-secondary">{flow.movie.note}</p>}
          {failure && <CopyLink kind="failure" name={`${flow.idx + 1}. ${flow.name}`} url={new URL(failure, location.origin).href} />}
          {previous && <Button variant="outline" size="sm" onClick={() => jumpToFailure(previous)}>Previous failure</Button>}
          {next && <Button variant="outline" size="sm" onClick={() => jumpToFailure(next)}>Next failure</Button>}
        </div>}
      </div>
    </details>}
  </article>;
}


function Details({ run, returning }: { run: RunDetails; returning?: boolean }) {
  const [filter, setFilter] = useState<string | null>(null);
  const shortcuts = useContext(FilterShortcuts);
  const report = useRef<HTMLDivElement>(null);
  const opened = useRef(false);
  useLayoutEffect(() => {
    if (opened.current) return;
    const target = linkedRunTarget(run, location.search);
    opened.current = true;
    if (document.activeElement !== document.body || document.querySelector('dialog[open], [role="menu"]')) return;
    if (target) jumpToFailure(target);
    else if (returning) document.getElementById('all-runs')?.focus();
  }, [run, returning]);
  const { causes, cause, failures, positions, visible, suite } = failureReview(run.flows, filter);
  const movie = suite?.movie;
  const navigate = useEffectEvent((event: KeyboardEvent) => {
    if (event.repeat || !listMove(event, false, shortcuts)) return;
    const target = event.target;
    if (!(target instanceof HTMLElement) || !report.current?.getClientRects().length
      || (target !== document.body && target.id !== 'all-runs' && !report.current.contains(target))
      || target.isContentEditable || target.closest('input, textarea, select, video, audio, [role="textbox"], [role="combobox"]')
      || document.querySelector('dialog[open], [role="menu"], [role="dialog"], [role="alertdialog"], [role="listbox"]')) return;
    if (event.key === 'Escape' && returning && !document.fullscreenElement) {
      event.preventDefault();
      document.getElementById('all-runs')?.click();
      return;
    }
    if (event.key !== 'j' && event.key !== 'k') return;
    const index = target.closest<HTMLElement>('[data-run-flow]')?.dataset.runFlow;
    const destination = adjacentFailure(failures, index === undefined ? null : Number(index), event.key);
    if (!destination) return;
    event.preventDefault();
    jumpToFailure(destination);
  });
  useEffect(() => {
    const handle = (event: KeyboardEvent) => navigate(event);
    document.addEventListener('keydown', handle);
    return () => document.removeEventListener('keydown', handle);
  }, []);
  const patch = selectorPatchLink(run);
  return <div ref={report} className="run-report">
    <RunHeading run={run} />
    <div className="run-layout">
      <div className="run-flows">
        <div className="run-flow-bar">
          <FlowCounts run={run} flows={run.flows} visible={filter !== null && failures.length > 0 ? visible.length : undefined} />
          {movie?.play && <Button variant="outline" size="sm" onClick={() => movie.play?.(undefined, shortcuts)}>
            <Play size={12} aria-hidden />Play suite video
          </Button>}
          {failures.length > 0 && <label className="ml-auto flex items-center gap-2 text-xs">Failures only
            <Switch aria-label="Failures only" checked={filter !== null} onCheckedChange={checked => setFilter(checked ? '' : null)} />
          </label>}
        </div>
        {failures.length > 0 && <div role="group" aria-label="Jump to first failure by cause" className="run-jumps">
          <span className="text-xs text-secondary">Jump to</span>
          {causes.map(({ value, label, first, count }) => <Button key={value} variant="outline" size="sm" title={first.label}
            onClick={() => {
              if (cause && cause !== value) flushSync(() => setFilter(value));
              jumpToFailure(first.target);
            }}>{label} <span className="text-secondary tabular-nums">{count}</span></Button>)}
          {filter !== null && causes.length > 1 && <Choice className="w-full sm:w-auto" ariaLabel="Filter failed flows by cause" value={cause}
            options={[{ value: '', label: 'All causes' }, ...causes]} onValueChange={setFilter} />}
          {patch && <a href={patch} className="ml-auto text-xs font-medium text-accent-text hover:underline">Review selector patch</a>}
        </div>}
        {movie?.note && <p role="status" className="mb-2 text-xs text-secondary">{movie.note}</p>}
        {!visible.length && <p role="status" className="py-4 text-secondary">No flows reported yet.</p>}
        <div className="run-timeline">
          {visible.map(flow => {
            const position = positions.get(flow.idx);
            return <Timeline key={flow.idx} flow={flow === suite ? { ...flow, movie: null } : flow}
              failure={position === undefined ? undefined : runLink(run.id, flow.idx, firstFailedStep(flow))}
              previous={position === undefined ? undefined : failures[position - 1]?.target}
              next={position === undefined ? undefined : failures[position + 1]?.target} />;
          })}
        </div>
      </div>
      <RunInfo run={run} />
    </div>
  </div>;
}

function RunPreview({ run, load }: { run: RunSummary; load: NonNullable<RunList['preview']> }) {
  const { id } = run;
  const source = [runSource(run), runElapsed(run)].filter(Boolean).join(' · ');
  const patch = selectorPatchLink(run);
  const [flows, setFlows] = useState<RunFlow[] | null>(null);
  const [error, setError] = useState('');
  const [attempt, retry] = useState(0);
  useNoAnswerCleared(error, setError, () => retry(value => value + 1));
  useEffect(() => {
    const request = new AbortController();
    load(id, request.signal).then(result => {
      if (!request.signal.aborted) { setFlows(result.flows); setError(''); }
    }).catch(reason => {
      if (!request.signal.aborted) setError(reason instanceof Error ? reason.message : 'Unable to load flows.');
    });
    return () => request.abort();
  }, [id, load, attempt]);
  return <div className="run-preview">
    <RunHeading run={run} />
    <div className="run-flows">
      <div className="run-flow-bar">
        <FlowCounts run={run} flows={flows ?? undefined} />
        {patch && <a href={patch} className="text-xs font-medium text-accent-text hover:underline">Review selector patch</a>}
      </div>
      {error ? <div role="alert" className="flex items-center justify-between gap-3 py-4">{error}
        <Button variant="outline" size="sm" onClick={() => { setError(''); retry(value => value + 1); }}>Retry</Button>
      </div> : !flows?.length ? <p role="status" className="py-4 text-secondary">{flows ? 'No flows reported yet.' : 'Loading flows…'}</p>
        : <PreviewFlows id={id} flows={flows} />}
    </div>
    {run.createdBy || run.serviceTier ? <details className="run-preview-info">
      <summary>Run information<span className="ml-auto text-secondary font-normal">{source}</span></summary>
      {run.createdBy && <p>Requested by {run.createdBy}</p>}
      {run.serviceTier && <p>{requestedServices(run.serviceTier, true)}</p>}
    </details> : <p className="py-2 text-xs text-secondary">{source}</p>}
    <RunLinks run={run} />
  </div>;
}

function PreviewFlows({ id, flows }: { id: string; flows: RunFlow[] }) {
  const { groups, remaining } = previewGroups(flows);
  if (!groups.length) return <FlowRows id={id} flows={remaining} />;
  return <>
    {groups.map(group => <div key={group.value}>
      {groups.length > 1 && <h3 className="mb-1 mt-2 text-xs font-medium text-secondary">
        {group.label} <span className="ml-1 tabular-nums">{group.flows.length}</span>
      </h3>}
      <FlowRows id={id} flows={group.flows} />
    </div>)}
    {!!remaining.length && <details className="run-preview-others">
      <summary>Other flows ({remaining.length})</summary>
      <FlowRows id={id} flows={remaining} />
    </details>}
  </>;
}

function FlowRows({ id, flows }: { id: string; flows: RunFlow[] }) {
  return <div className="run-timeline">{flows.map(flow => {
    const index = previewStep(flow);
    const step = index === undefined ? undefined : flow.steps?.[index];
    const href = runLink(id, flow.idx, index);
    const message = step?.message || flow.failureMessage || flow.skipReason;
    return <article key={flow.idx} className="run-flow">
      <h3 className="run-flow-heading">
        <span className="run-flow-title font-medium">{flow.idx + 1}. {href
          ? <a className="hover:underline" href={href}>{flow.name}</a> : flow.name}</span>
        <Outcome result={flow} />
        <span className="run-duration font-normal">{runDuration(flow)}</span>
      </h3>
      {step && index !== undefined && <p className="text-xs text-secondary">Step {index + 1} · {step.name}</p>}
      {message && <p className="mt-1 line-clamp-3 whitespace-pre-wrap text-xs">{message}</p>}
      {flow.status === 'failed' && index !== undefined && flow.steps && !!step?.suggestions?.length &&
        <Selectors steps={flow.steps} index={index} preview={flow.name} />}
    </article>;
  })}</div>;
}

function Listing({ results }: { results: RunList }) {
  const { selected, select, close } = usePreviewSelection<string>('run');
  const list = useRef<HTMLDivElement>(null);
  const toolbar = document.getElementById('refresh-runs')?.parentElement;
  useLayoutEffect(() => {
    if (!results.restore || document.activeElement !== document.body || document.querySelector('dialog[open], [role="menu"]')) return;
    const row = Array.from(list.current!.querySelectorAll<HTMLElement>('[data-list-key]'))
      .find(item => item.dataset.listKey === `run:${results.restore}`);
    (row ?? document.querySelector<HTMLInputElement>('#run-controls input'))?.focus();
    row?.closest('article')?.scrollIntoView({ block: 'nearest' });
  }, [results.restore]);
  const index = results.items.findIndex(run => run.id === selected);
  const run = results.items[index];
  const url = run && `/?run=${encodeURIComponent(run.id)}#runs`;
  if (selected && (!run || results.filtering)) select(null);
  return <div ref={list} inert={results.filtering} aria-busy={results.filtering} className="fleet-filter-results fleet-run-list flex flex-col" onClick={event => {
    if (event.defaultPrevented || event.button || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
    const href = (event.target as Element).closest('a')?.getAttribute('href');
    if (href && results.open?.(href)) event.preventDefault();
  }}>
    {toolbar && results.toggle && createPortal(<label className="flex items-center gap-2 text-xs text-secondary">
      Live updates <Switch checked={results.live} onCheckedChange={results.toggle} aria-label="Live updates" />
    </label>, toolbar)}
    {results.updates && <div className="fleet-bottom-action sticky bottom-4 z-10 order-last flex justify-center" role="status">
      <Button className="before:shadow-md" size="sm" onClick={() => {
        flushSync(() => results.updates?.());
        const row = list.current?.querySelector<HTMLElement>('[data-list-key]');
        row?.focus({ preventScroll: true });
        row?.scrollIntoView({ block: 'center' });
      }}>Show updated runs</Button>
    </div>}
    {results.items.map(item => <Summary key={item.id} run={item} preview={results.preview && (() => select(item.id))} />)}
    {run && results.preview && <PreviewDialog kind="run" itemKey={run.id} index={index} count={results.items.length}
      move={offset => select(results.items[index + offset]?.id ?? run.id)} open={() => { if (!results.open?.(url)) location.assign(url); }} close={close}
      action={<a className={buttonVariants({ size: 'sm' })} href={url}>Open Run <kbd>↵</kbd></a>}>
      <RunPreview run={run} load={results.preview} />
    </PreviewDialog>}
    {!results.items.length && <div className="fleet-empty">
      <ListChecks size={26} aria-hidden />
      <h3 className="text-sm font-medium text-foreground">No runs found</h3>
      <p>Change the filters or record a run from the command line.</p>
    </div>}
    <div className="mt-3 flex gap-2">
      {results.newer && <a className={buttonVariants({ variant: 'outline', size: 'sm' })} href={results.newer}>Newer</a>}
      {results.older && <a className={buttonVariants({ variant: 'outline', size: 'sm' })} href={results.older}>Older</a>}
    </div>
  </div>;
}

export const Runs = memo(function Runs({ results }: { results: RunResults | null }) {
  if (!results) return null;
  if ('loading' in results) return <p role="status" className="p-4 text-secondary">Loading runs…</p>;
  return 'run' in results ? <Details key={results.run.id} run={results.run} returning={results.returning} /> : <Listing results={results} />;
});
