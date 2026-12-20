import { useEffect, useRef, useState } from 'react';
import type { Connection } from '../lib/connection.ts';
import { callToolMessage } from '../lib/tools.ts';
import { GET_RUN_GOAL, SET_RUN_GOAL, problemSentence, runGoalChange, runGoalStatus } from '../lib/runGoal.ts';
import type { RunGoalStatus } from '../lib/runGoal.ts';
import { MacSwitch } from '../ui/MacSwitch.tsx';

export interface RunGoalProps {
  connection: Connection;
}

/** Settings ▸ Agents ▸ Goals: the run_goal switch and, under it, each agent's program. */
export function RunGoalSettings({ connection }: RunGoalProps) {
  const [status, setStatus] = useState<RunGoalStatus | null>(null);
  const [readFailed, setReadFailed] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const generation = useRef(0);

  useEffect(() => {
    setStatus(null);
    setReadFailed(false);
    setBusy(false);
    setError('');
    let pending = false;
    // Read when the pane opens and when the page comes back: the host looks for the programs
    // each time, so a program installed meanwhile shows as ready.
    async function refresh() {
      if (pending || document.hidden) return;
      const ticket = generation.current;
      pending = true;
      try {
        const result = await connection.request((id) => callToolMessage(id, '', GET_RUN_GOAL));
        if (ticket === generation.current) {
          setStatus(runGoalStatus(result));
          setReadFailed(false);
        }
      } catch {
        if (ticket === generation.current) setReadFailed(true);
      } finally {
        pending = false;
      }
    }
    void refresh();
    window.addEventListener('focus', refresh);
    document.addEventListener('visibilitychange', refresh);
    return () => {
      generation.current++;
      window.removeEventListener('focus', refresh);
      document.removeEventListener('visibilitychange', refresh);
    };
  }, [connection]);

  async function toggle(next: boolean) {
    if (busy || !status) return;
    const ticket = ++generation.current;
    setBusy(true);
    setError('');
    try {
      const answer = await connection.request((id) => callToolMessage(id, '', SET_RUN_GOAL, runGoalChange(status, next)));
      if (generation.current === ticket) setStatus(runGoalStatus(answer));
    } catch (err) {
      if (generation.current === ticket) setError(err instanceof Error ? err.message : 'Could not change the goals setting.');
    } finally {
      if (generation.current === ticket) {
        generation.current++;
        setBusy(false);
      }
    }
  }

  const title = status?.title ?? 'Let Agents Hand Goals to a Model';
  return (
    <div className="flex flex-col gap-2.5 py-2.5 text-[12px] text-primary">
      <div className="flex items-center justify-between gap-3">
        <div className="min-w-0">
          <div className="font-medium">{title}</div>
          {status && <div className="text-[11.5px] leading-snug text-secondary mt-0.5 break-words">
            {status.changeable ? status.description : status.reason}
          </div>}
        </div>
        <MacSwitch ariaLabel={title} checked={!!status?.enabled}
          disabled={busy || readFailed || !status || !status.changeable} onCheckedChange={(next) => void toggle(next)} />
      </div>
      {readFailed ? <div role="status" className="text-secondary">Couldn’t read the goals setting. Reopen Settings to try again.</div>
        : !status && <div role="status" className="text-secondary">Waiting for the goals setting from the host…</div>}
      {status && status.sources.length > 0 && (
        <ul className="flex flex-col divide-y divide-separator border-t border-separator">
          {status.sources.map((source) => (
            <li key={source.key} className="flex items-start justify-between gap-3 py-2">
              <div className="min-w-0">
                <div>{source.title}</div>
                {source.problem && <div className="text-[11.5px] leading-snug text-secondary mt-0.5 break-words">
                  {problemSentence(source.problem)}
                </div>}
              </div>
              <div className="flex flex-none items-center gap-1.5 text-secondary">
                <span aria-hidden className={`size-2 rounded-full ${source.ready ? 'bg-success' : 'bg-warning'}`} />
                {source.ready ? 'Ready' : 'Not Ready'}
              </div>
            </li>
          ))}
        </ul>
      )}
      {status?.changeable && <p className="text-[11.5px] leading-snug text-secondary">
        An agent sees the change the next time it connects.
      </p>}
      {error && <div className="text-error break-words" role="alert">{error}</div>}
    </div>
  );
}
