import { Camera } from 'lucide-react';
import { useCallback, useEffect, useRef, useState } from 'react';
import { CA_DEBUG_OPTIONS, CAMERA_MIRRORS, parseCameraFeed } from '../lib/simulatorTools.ts';
import type { CADebugOption, CameraMirror } from '../lib/simulatorTools.ts';
import { replyText } from '../lib/tools.ts';
import { errorMessage } from '../types.ts';
import type { CallTool } from '../types.ts';
import { MacCollapsibleCard } from '../ui/MacCollapsible.tsx';
import { Icon } from './Icon.tsx';
import { forPeople } from '../lib/wording.ts';

/**
 * The simulator's camera feed and debugging tools. `memoryWarningOnly` keeps only Simulate
 * Memory Warning, for an Android emulator, which has neither the camera feed nor the overlays.
 */
export function SimulatorControls({ callTool, toolNames, memoryWarningOnly = false }: {
  callTool: CallTool;
  toolNames: ReadonlySet<string>;
  memoryWarningOnly?: boolean;
}) {
  const canReadCamera = !memoryWarningOnly && toolNames.has('get_camera_feed');
  const canSetCamera = !memoryWarningOnly && toolNames.has('set_camera_feed');
  const canSetDebug = !memoryWarningOnly && toolNames.has('set_ca_debug');
  const canWarn = toolNames.has('simulate_memory_warning');
  const [camera, setCamera] = useState<ReturnType<typeof parseCameraFeed> | null>(null);
  // Why the camera's state could not be read. It stays in the camera's own card: the read is the
  // page's, not something the person asked for.
  const [cameraProblem, setCameraProblem] = useState('');
  const [debug, setDebug] = useState<Partial<Record<CADebugOption, boolean>>>({});
  const [busy, setBusy] = useState(false);
  const [status, setStatus] = useState('');
  const [error, setError] = useState('');
  const generation = useRef(0);

  const run = useCallback(async (operation: (current: () => boolean) => Promise<void>) => {
    const request = ++generation.current;
    const current = () => request === generation.current;
    setBusy(true);
    setStatus('');
    setError('');
    try {
      await operation(current);
    } catch (failure) {
      if (current()) setError(errorMessage(failure));
    } finally {
      if (current()) setBusy(false);
    }
  }, []);

  const readCamera = useCallback(async (current: () => boolean) => {
    try {
      const next = parseCameraFeed(await callTool('get_camera_feed'));
      if (!current()) return;
      setCamera(next);
      setCameraProblem('');
    } catch (failure) {
      if (current()) setCameraProblem(errorMessage(failure));
    }
  }, [callTool]);

  useEffect(() => {
    if (canReadCamera) void run(readCamera);
    return () => { generation.current += 1; };
  }, [canReadCamera, readCamera, run]);

  function changeCamera(args: { source: 'placeholder' | 'off' } | { mirror: CameraMirror }) {
    void run(async (current) => {
      const text = replyText(await callTool('set_camera_feed', args), 'camera reply');
      if (!current()) return;
      setStatus(forPeople(text));
      if (canReadCamera) {
        await readCamera(current);
      } else {
        setCamera((previous) => ({ source: 'off', mirror: 'auto', ...previous, ...args }));
      }
    });
  }

  function setDebugOption(option: CADebugOption, enabled: boolean) {
    void run(async (current) => {
      replyText(await callTool('set_ca_debug', { option, enabled }), 'debug reply');
      if (current()) {
        setDebug((previous) => ({ ...previous, [option]: enabled }));
        // The reply names the option as the tool does; say it as the switch does.
        const label = CA_DEBUG_OPTIONS.find(([key]) => key === option)?.[1] ?? option;
        setStatus(`Turned “${label}” ${enabled ? 'on' : 'off'}.`);
      }
    });
  }

  return (
    <>
      {(canReadCamera || canSetCamera) && (
        <MacCollapsibleCard ariaLabelledBy="simulator-camera" title="Simulator Camera"
          icon={<Camera className="w-[15px] h-[15px]" aria-hidden />}
          summary={cameraProblem ? 'Unavailable' : camera?.source.replaceAll('_', ' ')}>
          {cameraProblem && <p id="camera-problem" className="text-[11.5px] text-secondary break-words">{cameraProblem}</p>}
          {canReadCamera && (
            <button type="button" className="push-button small" disabled={busy}
              onClick={() => void run(readCamera)}>Refresh Camera</button>
          )}
          {canSetCamera && !cameraProblem && (
            <>
              <div className="flex gap-1.5">
                <button type="button" className="push-button small" aria-pressed={camera?.source === 'placeholder'}
                  disabled={busy} onClick={() => changeCamera({ source: 'placeholder' })}>Placeholder</button>
                <button type="button" className="push-button small" aria-pressed={camera?.source === 'off'}
                  disabled={busy} onClick={() => changeCamera({ source: 'off' })}>Off</button>
              </div>
              <label className="flex items-center justify-between gap-2 text-[11px]">
                Preview Mirroring
                <select className="mac-input capitalize" value={camera?.mirror ?? ''} disabled={busy}
                  onChange={(event) => changeCamera({ mirror: event.target.value as CameraMirror })}>
                  {!camera && <option value="" disabled>Choose…</option>}
                  {CAMERA_MIRRORS.map((mode) => <option key={mode} value={mode}>{mode}</option>)}
                </select>
              </label>
            </>
          )}
        </MacCollapsibleCard>
      )}
      {(canSetDebug || canWarn) && (
        <MacCollapsibleCard ariaLabelledBy="simulator-debug" title={memoryWarningOnly ? 'Debugging' : 'Simulator Debugging'}
          icon={<Icon name="slow-anim" />}>
          {canSetDebug && <h3 className="text-[11px] text-secondary">Core Animation Debug Overlays</h3>}
          {canSetDebug && CA_DEBUG_OPTIONS.map(([option, label]) => (
            <div key={option} className="flex items-center justify-between gap-2 text-[11px]">
              <span>{label}</span>
              <div className="mac-segmented flex-none" role="group" aria-label={label}>
                {[false, true].map((enabled) => (
                  <button key={String(enabled)} type="button" className="mac-segmented-item"
                    aria-pressed={(debug[option] ?? false) === enabled} disabled={busy}
                    onClick={() => setDebugOption(option, enabled)}>
                    {enabled ? 'On' : 'Off'}
                  </button>
                ))}
              </div>
            </div>
          ))}
          {canWarn && (
            <button type="button" className="push-button small" disabled={busy} onClick={() => void run(async (current) => {
              const text = replyText(await callTool('simulate_memory_warning'), 'memory warning reply');
              if (current()) setStatus(text);
            })}>Simulate Memory Warning</button>
          )}
        </MacCollapsibleCard>
      )}
      {status && <p className="text-[11px] text-secondary" role="status">{status}</p>}
      {error && <p className="text-[11px] text-error" role="alert">{error}</p>}
    </>
  );
}
