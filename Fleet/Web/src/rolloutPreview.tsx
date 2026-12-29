// Only the standalone rollout.html preview uses this reader. It has no hub or update client.
import { useRef, useState } from 'react';
import { createRoot } from 'react-dom/client';
import { RolloutStatus } from './RolloutStatus.tsx';
import { readRollout, reportLimit, stateLabel, type Rollout } from './rolloutStatus.ts';
import './style.css';
import './rolloutStatus.css';

type Result = Rollout | 'reading' | 'invalid' | 'oversized' | null;

function Preview() {
  const file = useRef<HTMLInputElement>(null);
  const paste = useRef<HTMLTextAreaElement>(null);
  const revision = useRef(0);
  const [result, show] = useState<Result>(null);
  const report = typeof result === 'object' ? result : null;

  function read(text: string) {
    revision.current++;
    paste.current!.value = '';
    show(readRollout(text) ?? 'invalid');
  }

  async function open(input: HTMLInputElement) {
    const report = input.files?.[0];
    if (!report) return;
    input.value = '';
    paste.current!.value = '';
    const request = ++revision.current;
    if (report.size > reportLimit) return show('oversized');
    show('reading');
    const text = await report.text().catch(() => '');
    // A slower file read cannot bring back a report the operator has replaced.
    if (request === revision.current) read(text);
  }

  return <>
    <header>
      <div className="rollout-line">
        <h1 className="font-semibold">Tether Fleet updates</h1>
        <span className="rounded-full bg-muted px-3 py-1 text-xs font-semibold">Simulation</span>
      </div>
      <p className="mt-1 text-xs text-secondary">This page reads a saved report on this device. It cannot start updates or contact a hub.</p>
    </header>
    <section className="rollout-card" aria-label="Read a simulation report">
      <div className="rollout-line">
        <label className="font-medium" htmlFor="cli-report">Paste a CLI report</label>
        <input hidden type="file" ref={file} accept=".json,application/json" onChange={event => open(event.currentTarget)} />
        <button type="button" onClick={() => file.current?.click()}>Open JSON file</button>
      </div>
      <textarea ref={paste} id="cli-report" rows={3} aria-describedby="report-help"
        autoComplete="off" autoCapitalize="none" spellCheck={false} onChange={event => {
          revision.current++;
          const field = event.currentTarget;
          const tooLarge = field.value.length > reportLimit;
          if (tooLarge) field.value = '';
          show(tooLarge ? 'oversized' : null);
        }} />
      <div className="rollout-line">
        <p id="report-help" className="text-xs text-secondary">Simulation JSON, up to 64 KiB</p>
        <button type="button" className="primary" onClick={() => read(paste.current!.value)}>Read report</button>
      </div>
      <p role="status" className={result === 'reading' ? '' : 'sr-only'}>
        {result === 'reading' && 'Reading file…'}
        {report && `Simulation report loaded. Target ${report.target}. ${stateLabel[report.state]}.${report.recoveryPending ? ' Recovery pending.' : ''}`}
      </p>
      {result === 'oversized' && <p className="text-error" role="alert">Report too large. Use a CLI report up to 64 KiB.</p>}
      {result === 'invalid' && <p className="text-error" role="alert">Couldn’t read this report. Export a fresh simulation report from the CLI and try again.</p>}
    </section>
    {report && <RolloutStatus report={report} />}
  </>;
}

createRoot(document.getElementById('rollout')!).render(<Preview />);
