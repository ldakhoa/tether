import { Camera } from 'lucide-react';
import { useCallback, useEffect, useRef, useState } from 'react';
import {
  CA_DEBUG_OPTIONS, CAMERA_MIRRORS, debugOptions, parseCameraFeed, rememberDebugOption,
  type CADebugOption, type CameraMirror,
} from '../lib/simulatorTools.ts';
import { replyText } from '../lib/tools.ts';
import { forPeople } from '../lib/wording.ts';
import { errorMessage, type CallTool } from '../types.ts';
import { MacCollapsibleCard } from '../ui/MacCollapsible.tsx';
import { MacSelect } from '../ui/MacSelect.tsx';
import { MacSwitch } from '../ui/MacSwitch.tsx';
import { Icon } from './Icon.tsx';

// The host may have selected a source the browser can only display.
const cameraSources = [{ value: 'off', label: 'Off' }, { value: 'placeholder', label: 'Placeholder' }];

function cameraTitle(source: string) {
  if (source === 'mac_camera') return 'Mac Camera';
  return source.charAt(0).toUpperCase() + source.slice(1).replaceAll('_', ' ');
}

/**
 * The simulator's camera feed and debugging tools. `memoryWarningOnly` keeps only Simulate
 * Memory Warning, for an Android emulator, which has neither the camera feed nor the overlays.
 */
export function SimulatorControls({
  deviceId, callTool, toolNames, slowAnimations, onSlowAnimationsChange, memoryWarningOnly = false,
}: {
  deviceId: string;
  callTool: CallTool;
  toolNames: ReadonlySet<string>;
  slowAnimations?: boolean;
  onSlowAnimationsChange?: () => void;
  memoryWarningOnly?: boolean;
}) {
  const canReadCamera = !memoryWarningOnly && toolNames.has('get_camera_feed');
  const canSetCamera = !memoryWarningOnly && toolNames.has('set_camera_feed');
  const canSetDebug = !memoryWarningOnly && toolNames.has('set_ca_debug');
  const canWarn = toolNames.has('simulate_memory_warning');
  const [camera, setCamera] = useState<ReturnType<typeof parseCameraFeed> | null>(null);
  const sourceTitle = camera ? cameraTitle(camera.source) : undefined;
  // Why the camera's state could not be read. It stays in the camera's own card: the read is the
  // page's, not something the person asked for.
  const [cameraProblem, setCameraProblem] = useState('');
  const [debug, setDebug] = useState(() => debugOptions(deviceId));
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
      const next = rememberDebugOption(deviceId, option, enabled);
      if (!current()) return;
      setDebug(next);
      if (option === 'slow_animations') onSlowAnimationsChange?.();
    });
  }

  return (
    <>
      {(canReadCamera || canSetCamera) && (
        <MacCollapsibleCard ariaLabelledBy="simulator-camera" title="Simulator Camera"
          icon={<Camera className="w-[15px] h-[15px]" aria-hidden />}
          summary={cameraProblem ? 'Unavailable' : sourceTitle}>
          {cameraProblem && <p id="camera-problem" className="text-[11.5px] text-secondary break-words">{cameraProblem}</p>}
          {canReadCamera && (
            <button type="button" className="push-button small" disabled={busy}
              onClick={() => void run(readCamera)}>Refresh Camera</button>
          )}
          {canSetCamera && !cameraProblem && (
            <>
              <div className="flex items-center justify-between gap-2 text-[12px]">
                <label htmlFor="camera-source">Camera Source</label>
                <MacSelect
                  id="camera-source"
                  ariaLabel="Camera Source"
                  variant="popup"
                  placeholder={sourceTitle ?? 'Choose…'}
                  value={camera?.source ?? null}
                  disabled={busy}
                  options={cameraSources}
                  onValueChange={source => {
                    if (source === 'off' || source === 'placeholder') changeCamera({ source });
                  }}
                />
              </div>
              <div className="flex items-center justify-between gap-2 text-[12px]">
                <label htmlFor="preview-mirroring">Preview Mirroring</label>
                <MacSelect
                  id="preview-mirroring"
                  ariaLabel="Preview Mirroring"
                  variant="popup"
                  placeholder="Choose…"
                  value={camera?.mirror ?? null}
                  disabled={busy}
                  options={CAMERA_MIRRORS.map(value => ({ value, label: value[0].toUpperCase() + value.slice(1) }))}
                  onValueChange={mirror => changeCamera({ mirror: mirror as CameraMirror })}
                />
              </div>
            </>
          )}
        </MacCollapsibleCard>
      )}
      {(canSetDebug || canWarn) && (
        <MacCollapsibleCard ariaLabelledBy="simulator-debug" title={memoryWarningOnly ? 'Debugging' : 'Simulator Debugging'}
          icon={<Icon name="slow-anim" />}>
          {canSetDebug && <h3 className="text-[11px] text-secondary">Core Animation Debug Overlays</h3>}
          {canSetDebug && (
            <div className="divide-y divide-separator">
              {CA_DEBUG_OPTIONS.map(([option, label]) => (
                <div key={option} className="flex items-center justify-between gap-2 min-h-[35px] text-[12px]">
                  <label htmlFor={`ca-debug-${option}`}>{label}</label>
                  <MacSwitch
                    id={`ca-debug-${option}`}
                    checked={(option === 'slow_animations' ? slowAnimations : undefined) ?? debug[option] ?? false}
                    disabled={busy}
                    onCheckedChange={(enabled) => setDebugOption(option, enabled)}
                  />
                </div>
              ))}
            </div>
          )}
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
