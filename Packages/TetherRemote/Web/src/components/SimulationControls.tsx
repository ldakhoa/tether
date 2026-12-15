import { Clock, Columns2, Fingerprint, Hand, Keyboard, Smartphone, Wifi } from 'lucide-react';
import { useMemo, useState, type ReactNode } from 'react';
import {
  BIOMETRIC_ACTIONS, COMMON_TIME_ZONES, FOLD_SEQUENCES, GESTURES, RADIOS,
  foldArguments, simulationFeatures, splitActions, timeZoneArguments,
} from '../lib/deviceSimulation.ts';
import { replyText } from '../lib/tools.ts';
import { forPeople } from '../lib/wording.ts';
import { errorMessage, type CallTool, type Device, type MirrorView } from '../types.ts';
import { MacCollapsibleCard } from '../ui/MacCollapsible.tsx';
import { MacSegmentedControl } from '../ui/MacControls.tsx';
import { MacMenu, MacMenuItem } from '../ui/MacMenu.tsx';
import { MacSelect } from '../ui/MacSelect.tsx';

const SENSORS = [{ value: 'face_id', label: 'Face ID' }, { value: 'touch_id', label: 'Touch ID' }] as const;
const ZONES = [...COMMON_TIME_ZONES, { value: 'custom', label: 'Other…' }];
const INTERVALS = [
  { value: '500', label: '0.5 s' }, { value: '1000', label: '1 s' }, { value: '2000', label: '2 s' },
];

type SimulationTool = 'simulate_biometric' | 'set_radio' | 'set_time_zone' | 'split_view' | 'gesture' | 'fold_timeline' | 'press_key' | 'type_text';

/** These tools report the result of an action. They have no corresponding settings to poll. */
function ActionCard({ title, icon, tool, callTool, children }: {
  title: string;
  icon: ReactNode;
  tool: SimulationTool;
  callTool: CallTool;
  children: (run: (args: Record<string, unknown>) => void, busy: boolean, clearResult: () => void) => ReactNode;
}) {
  const [busy, setBusy] = useState(false);
  const [status, setStatus] = useState('');
  const [error, setError] = useState('');

  function clearResult() {
    setError('');
    setStatus('');
  }

  async function run(args: Record<string, unknown>) {
    if (busy) return;
    setBusy(true);
    clearResult();
    try {
      const message = replyText(await callTool(tool, args), 'device reply');
      setStatus(tool === 'type_text' ? 'Sent hardware keystrokes.' : forPeople(message.trim()) || 'Done.');
    } catch (failure) {
      setError(errorMessage(failure));
    } finally {
      setBusy(false);
    }
  }

  return (
    <MacCollapsibleCard title={title} icon={icon} ariaLabelledBy={`settings-${tool}`}>
      {children(run, busy, clearResult)}
      {busy && <p role="status" className="text-[11px] text-secondary">Waiting for the device…</p>}
      {status && <p role="status" className="text-[11px] text-secondary whitespace-pre-line break-words">{status}</p>}
      {error && <p role="alert" className="text-[11px] text-error break-words">{error}</p>}
    </MacCollapsibleCard>
  );
}

function TimeZoneControls({ callTool, android }: { callTool: CallTool; android: boolean }) {
  const [choice, setChoice] = useState('');
  const [custom, setCustom] = useState('');
  const args = useMemo(() => timeZoneArguments(choice === 'custom' ? custom : choice), [choice, custom]);

  return (
    <ActionCard title="Time Zone" icon={<Clock size={15} aria-hidden />} tool="set_time_zone" callTool={callTool}>
      {(run, busy) => (
        <form className="flex flex-col gap-2" onSubmit={(event) => {
          event.preventDefault();
          if (args) run(args);
        }}>
          <MacSelect ariaLabel="Device time zone" placeholder="Choose a time zone…" value={choice}
            options={ZONES} onValueChange={setChoice} disabled={busy} />
          {choice === 'custom' && (
            <>
              <input type="text" aria-label="IANA time zone" placeholder="America/Chicago" className="mac-input"
                spellCheck={false} autoComplete="off" maxLength={128} value={custom} disabled={busy}
                onChange={(event) => setCustom(event.target.value)} />
              {custom && !args && <p className="text-[11px] text-secondary">Enter an IANA time zone such as Asia/Singapore.</p>}
            </>
          )}
          <p className="text-[11px] text-secondary">
            {android ? 'Setting a time zone turns off automatic detection. Reset to turn it back on.'
              : 'Relaunch apps to apply the change. Restarting the simulator restores its default time zone.'}
          </p>
          <div className="flex gap-1.5">
            <button type="button" className="push-button small" disabled={busy} onClick={() => run({ zone: 'reset' })}>Reset</button>
            <button type="submit" className="push-button small flex-1 primary" disabled={busy || !args}>Set Time Zone</button>
          </div>
        </form>
      )}
    </ActionCard>
  );
}

const KEYBOARD_MODES = [
  { value: 'keys', label: 'Key Sequence' },
  { value: 'us', label: 'US' }, { value: 'gb', label: 'British' },
  { value: 'fr', label: 'French' }, { value: 'de', label: 'German' },
];

function KeyboardControls({ callTool, layouts }: { callTool: CallTool; layouts: boolean }) {
  const [mode, setMode] = useState('keys');
  const [input, setInput] = useState('');
  const keys = mode === 'keys' || !layouts;
  const sequence = input.trim().split(/\s+/).filter(Boolean);
  const valid = keys ? sequence.length > 0 && sequence.length <= 200 : input.length > 0 && [...input].length <= 500;
  return (
    <ActionCard title="Hardware Keyboard" icon={<Keyboard size={15} aria-hidden />}
      tool={keys ? 'press_key' : 'type_text'} callTool={callTool}>
      {(run, busy, clearResult) => (
        <form className="flex flex-col gap-2" onSubmit={(event) => {
          event.preventDefault();
          if (!valid || busy) return;
          run(keys ? { sequence } : { text: input, layout: mode });
          setInput('');
        }}>
          {layouts && <MacSelect ariaLabel="Keyboard layout or sequence" value={mode} options={KEYBOARD_MODES}
            disabled={busy} onValueChange={(value) => {
              if (keys !== (value === 'keys')) setInput('');
              clearResult();
              setMode(value);
            }} />}
          <input className="mac-input" type="text" aria-label={keys ? 'Key sequence' : 'Text to type'}
            placeholder={keys ? 'cmd+a delete tab' : 'Text to type'} autoComplete="off" spellCheck={false}
            disabled={busy} value={input} onChange={(event) => setInput(event.target.value)} />
          <p className="text-[11px] text-secondary">{keys ? 'Separate up to 200 keys with spaces. Join modifiers with +.'
            : 'Match the active layout on the device. Up to 500 characters.'}</p>
          <button type="submit" className="push-button small primary" disabled={busy || !valid}>
            {keys ? 'Send Key Sequence' : 'Type with Layout'}
          </button>
        </form>
      )}
    </ActionCard>
  );
}

export function SimulationControls({ device, mirror, callTool, toolNames }: {
  device: Device;
  mirror: MirrorView;
  callTool: CallTool;
  toolNames: ReadonlySet<string>;
}) {
  const features = simulationFeatures(device, toolNames, mirror);
  const arrange = features.split ? splitActions(device, mirror) : [];
  const [sensor, setSensor] = useState<typeof SENSORS[number]['value']>('face_id');
  const [interval, setIntervalMs] = useState('1000');

  return (
    <>
      {features.biometric && (
        <ActionCard title="Biometrics" icon={<Fingerprint size={15} aria-hidden />} tool="simulate_biometric" callTool={callTool}>
          {(run, busy) => (
            <>
              <MacSegmentedControl ariaLabel="Biometric sensor" options={SENSORS} value={sensor} onChange={setSensor} disabled={busy} />
              <div className="grid grid-cols-2 gap-1.5">
                {BIOMETRIC_ACTIONS.map(([action, label]) => (
                  <button key={action} type="button" className="push-button small" disabled={busy}
                    onClick={() => run({ sensor, action })}>{label}</button>
                ))}
              </div>
              <p className="text-[11px] text-secondary">Use Match or No Match when an app asks you to authenticate.</p>
            </>
          )}
        </ActionCard>
      )}
      {features.radio && (
        <ActionCard title="Connectivity" icon={<Wifi size={15} aria-hidden />} tool="set_radio" callTool={callTool}>
          {(run, busy) => RADIOS.map(([radio, label]) => (
            <div key={radio} className="flex items-center justify-between gap-2 text-[12px]">
              {label}
              <div className="flex gap-1.5" role="group" aria-label={label}>
                {[false, true].map((enabled) => (
                  <button key={String(enabled)} type="button" className="push-button small w-11" disabled={busy}
                    aria-label={`Turn ${label} ${enabled ? 'on' : 'off'}`}
                    onClick={() => run({ radio, enabled })}>{enabled ? 'On' : 'Off'}</button>
                ))}
              </div>
            </div>
          ))}
        </ActionCard>
      )}
      {features.zone && <TimeZoneControls callTool={callTool} android={device.platform === 'android'} />}
      {features.split && (
        <ActionCard title="Split View" icon={<Columns2 size={15} aria-hidden />} tool="split_view" callTool={callTool}>
          {(run, busy) => (
            <div className="flex gap-1.5">
              <button type="button" className="push-button small flex-1" disabled={busy}
                onClick={() => run({ action: 'status' })}>Check Status</button>
              {arrange.length > 0 && (
                <MacMenu trigger={<button type="button" className="push-button small flex-1" disabled={busy}>Arrange…</button>}>
                  {arrange.map(([action, label]) => (
                    <MacMenuItem key={action} label={label} onClick={() => run({ action })} />
                  ))}
                </MacMenu>
              )}
            </div>
          )}
        </ActionCard>
      )}
      {mirror.deviceId === device.id && mirror.status === 'live' && mirror.capabilities?.keyboard && toolNames.has('press_key') && (
        <KeyboardControls callTool={callTool} layouts={device.platform !== 'android' && toolNames.has('type_text')} />
      )}
      {features.gesture && (
        <ActionCard title="Two-Finger Gestures" icon={<Hand size={15} aria-hidden />} tool="gesture" callTool={callTool}>
          {(run, busy) => (
            <>
              <p className="text-[11px] text-secondary">Gestures start at the center of the screen.</p>
              <div className="grid grid-cols-2 gap-1.5">
                {GESTURES.map(([label, args]) => (
                  <button key={label} type="button" className="push-button small" disabled={busy}
                    onClick={() => run(args)}>{label}</button>
                ))}
              </div>
            </>
          )}
        </ActionCard>
      )}
      {features.fold && (
        <ActionCard title="Fold Sequence" icon={<Smartphone size={15} aria-hidden />} tool="fold_timeline" callTool={callTool}>
          {(run, busy) => (
            <>
              <div className="flex justify-between items-center text-[12px]">
                Time per Step
                <MacSelect variant="inline" ariaLabel="Time per step" disabled={busy}
                  options={INTERVALS} value={interval} onValueChange={setIntervalMs} />
              </div>
              {FOLD_SEQUENCES.map(([label, angles]) => (
                <button key={label} type="button" className="push-button small" disabled={busy}
                  onClick={() => run(foldArguments(angles, Number(interval)))}>{label}</button>
              ))}
              <p className="text-[11px] text-secondary">The hinge moves in 90° steps. Switching displays may take longer.</p>
            </>
          )}
        </ActionCard>
      )}
    </>
  );
}
