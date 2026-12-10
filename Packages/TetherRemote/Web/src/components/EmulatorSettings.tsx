// The Settings tab's Battery, Emulated Network and Cellular sections: what an Android emulator's
// battery reports, how its own network link is slowed, and what its cellular radio reports. All
// of them go through set_device_setting.

import { useState } from 'react';
import type { ReactNode } from 'react';
import {
  batteryChoiceLabel,
  cellularStateLabel,
  customLatency,
  customSpeed,
  latencyLabel,
  latencyPresetLabel,
  SIGNAL_LEVELS,
  signalLevelLabel,
  speedLabel,
  speedPresetLabel,
  speedPresetOrder,
} from '../lib/emulatorLink.ts';
import type { NetworkLatencyValue, NetworkSpeedValue } from '../lib/emulatorLink.ts';
import { MacSelect } from '../ui/MacSelect.tsx';
import { MacSlider } from '../ui/MacSlider.tsx';
import { Icon } from './Icon.tsx';

export interface EmulatorSetting<T> {
  value: T | null;
  supported: boolean;
  reason: string | null;
  choices: string[];
}

type Apply = (setting: string, value: string | number) => void;

/** A setting the section shows: one the device can change, or one it at least reports. */
export function shown(setting: EmulatorSetting<unknown> | undefined): setting is EmulatorSetting<unknown> {
  return !!setting && (setting.supported || setting.value !== null);
}

const CUSTOM = 'custom';

function Label({ icon, label }: { icon: string; label: string }) {
  return (
    <span className="inline-flex items-center gap-2 min-w-0">
      <Icon name={icon} className="icon w-[15px] h-[15px] text-secondary" />
      <span className="text-[12px] text-primary truncate">{label}</span>
    </span>
  );
}

function ReadOnly({ icon, label, text, reason }: { icon: string; label: string; text: string; reason: string | null }) {
  return (
    <div className="flex items-center justify-between gap-2 min-h-[35px] py-1">
      <Label icon={icon} label={label} />
      <small className="text-[11.5px] text-secondary text-right truncate" title={reason ?? undefined}>{text}</small>
    </div>
  );
}

function BatteryLevel({ setting, editable, busy, onApply }: {
  setting: EmulatorSetting<number>; editable: boolean; busy: boolean; onApply: (percent: number) => void;
}) {
  const initial = setting.value ?? 0;
  const [percent, setPercent] = useState(initial);
  if (!editable || !setting.supported) {
    return <ReadOnly icon="battery" label="Level" text={setting.value === null ? 'Unavailable' : `${setting.value}%`} reason={setting.reason} />;
  }
  return (
    <div className="flex items-center justify-between gap-3 min-h-[36px] py-1">
      <Label icon="battery" label="Level" />
      <div className="flex items-center gap-2 w-[52%] min-w-[112px]">
        <MacSlider
          min={0}
          max={100}
          step={1}
          value={percent}
          disabled={busy}
          ticks={11}
          ariaLabel="Battery Level"
          ariaValueText={`${percent}%`}
          title={`${percent}%`}
          className="flex-1"
          onValueChange={setPercent}
          onValueCommitted={(next) => {
            if (setting.value === null || next !== initial) onApply(next);
          }}
        />
        <span className="min-w-[4.2ch] text-[11px] text-secondary tabular-nums text-right">{percent}%</span>
      </div>
    </div>
  );
}

function BatteryChoice({ name, icon, label, setting, editable, busy, onApply }: {
  name: 'charger' | 'battery_status' | 'battery_health';
  icon: string;
  label: string;
  setting: EmulatorSetting<string>;
  editable: boolean;
  busy: boolean;
  onApply: Apply;
}) {
  const current = setting.value === null ? null : batteryChoiceLabel(name, setting.value);
  if (!editable || !setting.supported) {
    return <ReadOnly icon={icon} label={label} text={current ?? 'Unavailable'} reason={setting.reason} />;
  }
  return (
    <div className="flex items-center justify-between gap-2 min-h-[35px] py-1">
      <Label icon={icon} label={label} />
      <MacSelect
        variant="inline"
        ariaLabel={label}
        value={setting.value}
        options={setting.choices.map((choice) => ({ value: choice, label: batteryChoiceLabel(name, choice) }))}
        placeholder="Unknown"
        disabled={busy}
        className="max-w-[54%]"
        onValueChange={(next) => onApply(name, next)}
      />
    </div>
  );
}

export function BatteryControls({ level, charger, status, health, editable, busy, onApply }: {
  level?: EmulatorSetting<number>;
  charger?: EmulatorSetting<string>;
  status?: EmulatorSetting<string>;
  health?: EmulatorSetting<string>;
  editable: boolean;
  busy: boolean;
  onApply: Apply;
}) {
  return (
    <section className="mac-card px-2.5 divide-y divide-separator" aria-label="Battery">
      {shown(level) && (
        <BatteryLevel
          key={level.value ?? 'unknown'}
          setting={level}
          editable={editable}
          busy={busy}
          onApply={(percent) => onApply('battery_level', percent)}
        />
      )}
      {shown(charger) && <BatteryChoice name="charger" icon="plug" label="Charger" setting={charger} editable={editable} busy={busy} onApply={onApply} />}
      {shown(status) && <BatteryChoice name="battery_status" icon="bolt" label="Status" setting={status} editable={editable} busy={busy} onApply={onApply} />}
      {shown(health) && <BatteryChoice name="battery_health" icon="battery" label="Health" setting={health} editable={editable} busy={busy} onApply={onApply} />}
    </section>
  );
}

/** A row whose value is picked from a menu, or only read when it cannot be changed. */
function MenuRow({ icon, label, value, choices, title, reason, editable, busy, onPick }: {
  icon: string;
  label: string;
  value: string | null;
  choices: string[];
  title: (choice: string) => string;
  reason: string | null;
  editable: boolean;
  busy: boolean;
  onPick: (choice: string) => void;
}) {
  if (!editable) {
    return <ReadOnly icon={icon} label={label} text={value === null ? 'Unavailable' : title(value)} reason={reason} />;
  }
  return (
    <div className="flex items-center justify-between gap-2 min-h-[35px] py-1">
      <Label icon={icon} label={label} />
      <MacSelect
        variant="inline"
        ariaLabel={label}
        value={value}
        options={choices.map((choice) => ({ value: choice, label: title(choice) }))}
        placeholder="Unknown"
        disabled={busy}
        className="max-w-[54%]"
        onValueChange={onPick}
      />
    </div>
  );
}

export function CellularControls({ data, voice, signal, editable, busy, onApply }: {
  data?: EmulatorSetting<string>;
  voice?: EmulatorSetting<string>;
  signal?: EmulatorSetting<number>;
  editable: boolean;
  busy: boolean;
  onApply: Apply;
}) {
  return (
    <section className="mac-card px-2.5" aria-label="Cellular">
      <div className="divide-y divide-separator">
        {shown(data) && (
          <MenuRow
            icon="network"
            label="Data"
            value={data.value}
            choices={data.choices}
            title={cellularStateLabel}
            reason={data.reason}
            editable={editable && data.supported}
            busy={busy}
            onPick={(state) => onApply('cellular_data', state)}
          />
        )}
        {shown(voice) && (
          <MenuRow
            icon="phone"
            label="Voice"
            value={voice.value}
            choices={voice.choices}
            title={cellularStateLabel}
            reason={voice.reason}
            editable={editable && voice.supported}
            busy={busy}
            onPick={(state) => onApply('cellular_voice', state)}
          />
        )}
        {shown(signal) && (
          <MenuRow
            icon="status-bar"
            label="Signal"
            value={signal.value === null ? null : String(signal.value)}
            choices={SIGNAL_LEVELS.map(String)}
            title={(level) => signalLevelLabel(Number(level))}
            reason={signal.reason}
            editable={editable && signal.supported}
            busy={busy}
            onPick={(level) => onApply('signal_strength', Number(level))}
          />
        )}
      </div>
      {shown(signal) && signal.supported && (
        <p className="pb-2 text-[11px] text-secondary">
          The device takes up to 15 seconds to show a new signal strength. Newer system images drift back to full
          strength, and may show 0 or 1 only briefly.
        </p>
      )}
    </section>
  );
}

function NumberField({ label, value, busy, onChange }: {
  label: string; value: string; busy: boolean; onChange: (value: string) => void;
}) {
  return (
    <label className="flex flex-col gap-1 text-[11px] text-secondary">
      {label}
      <input
        type="number"
        className="mac-input tabular-nums"
        min={0}
        step="any"
        required
        value={value}
        disabled={busy}
        onChange={(event) => onChange(event.target.value)}
      />
    </label>
  );
}

/** Two number fields and a Set button for a custom speed or delay. */
function CustomPair({ labels, initial, unit, busy, check, onSubmit }: {
  labels: [string, string];
  initial: [string, string];
  unit: string;
  busy: boolean;
  check: (first: string, second: string) => { value: string } | { error: string };
  onSubmit: (value: string) => void;
}) {
  const [first, setFirst] = useState(initial[0]);
  const [second, setSecond] = useState(initial[1]);
  const [error, setError] = useState('');
  return (
    <form
      className="flex flex-col gap-1.5 pb-2"
      onSubmit={(event) => {
        event.preventDefault();
        const result = check(first, second);
        if ('error' in result) {
          setError(result.error);
        } else {
          setError('');
          onSubmit(result.value);
        }
      }}
    >
      <div className="grid grid-cols-[1fr_1fr_auto] items-end gap-1.5">
        <NumberField label={`${labels[0]} (${unit})`} value={first} busy={busy} onChange={setFirst} />
        <NumberField label={`${labels[1]} (${unit})`} value={second} busy={busy} onChange={setSecond} />
        <button type="submit" className="push-button small" disabled={busy}>Set</button>
      </div>
      {error && <p className="text-[11px] text-error" role="alert">{error}</p>}
    </form>
  );
}

function LinkRow({ icon, label, setting, presets, presetLabel, currentLabel, editable, busy, custom, onPreset }: {
  icon: string;
  label: string;
  setting: EmulatorSetting<{ preset: string | null }>;
  presets: string[];
  presetLabel: (preset: string) => string;
  currentLabel: string | null;
  editable: boolean;
  busy: boolean;
  custom: (show: boolean) => ReactNode;
  onPreset: (preset: string) => void;
}) {
  const [customOpen, setCustomOpen] = useState(false);
  if (!editable || !setting.supported) {
    return <ReadOnly icon={icon} label={label} text={currentLabel ?? 'Unavailable'} reason={setting.reason} />;
  }
  const isCustom = setting.value !== null && setting.value.preset === null;
  const selected = customOpen || isCustom ? CUSTOM : setting.value?.preset ?? null;
  const options = [
    ...presets.map((preset) => ({ value: preset, label: presetLabel(preset) })),
    { value: CUSTOM, label: isCustom && currentLabel ? currentLabel : 'Custom…' },
  ];
  return (
    <div className="flex flex-col">
      <div className="flex items-center justify-between gap-2 min-h-[35px] py-1">
        <Label icon={icon} label={label} />
        <MacSelect
          variant="inline"
          ariaLabel={label}
          value={selected}
          options={options}
          placeholder="Unknown"
          disabled={busy}
          className="max-w-[60%]"
          onValueChange={(next) => {
            if (next === CUSTOM) {
              setCustomOpen(true);
            } else {
              setCustomOpen(false);
              onPreset(next);
            }
          }}
        />
      </div>
      {custom(customOpen || isCustom)}
    </div>
  );
}

export function NetworkLinkControls({ speed, latency, editable, busy, onApply }: {
  speed?: EmulatorSetting<NetworkSpeedValue>;
  latency?: EmulatorSetting<NetworkLatencyValue>;
  editable: boolean;
  busy: boolean;
  onApply: Apply;
}) {
  const speedValue = speed?.value ?? null;
  const latencyValue = latency?.value ?? null;
  return (
    <section className="mac-card px-2.5" aria-label="Emulated Network">
      <div className="divide-y divide-separator">
        {shown(speed) && (
          <LinkRow
            key={`speed-${speedValue?.upload_kbps}:${speedValue?.download_kbps}`}
            icon="network"
            label="Speed"
            setting={speed}
            presets={speedPresetOrder(speed.choices)}
            presetLabel={speedPresetLabel}
            currentLabel={speedValue && speedLabel(speedValue)}
            editable={editable}
            busy={busy}
            onPreset={(preset) => onApply('network_speed', preset)}
            custom={(show) => show && (
              <CustomPair
                labels={['Upload', 'Download']}
                initial={[String(speedValue?.upload_kbps ?? ''), String(speedValue?.download_kbps ?? '')]}
                unit="kbps"
                busy={busy}
                check={customSpeed}
                onSubmit={(value) => onApply('network_speed', value)}
              />
            )}
          />
        )}
        {shown(latency) && (
          <LinkRow
            key={`latency-${latencyValue?.minimum_ms}:${latencyValue?.maximum_ms}`}
            icon="timer"
            label="Latency"
            setting={latency}
            presets={latency.choices}
            presetLabel={latencyPresetLabel}
            currentLabel={latencyValue && latencyLabel(latencyValue)}
            editable={editable}
            busy={busy}
            onPreset={(preset) => onApply('network_latency', preset)}
            custom={(show) => show && (
              <CustomPair
                labels={['Minimum', 'Maximum']}
                initial={[String(latencyValue?.minimum_ms ?? ''), String(latencyValue?.maximum_ms ?? '')]}
                unit="ms"
                busy={busy}
                check={customLatency}
                onSubmit={(value) => onApply('network_latency', value)}
              />
            )}
          />
        )}
      </div>
      <p className="pb-2 text-[11px] text-secondary">
        Slows all of the emulator’s traffic. The Network tab’s conditions slow only the requests it captures.
      </p>
    </section>
  );
}
