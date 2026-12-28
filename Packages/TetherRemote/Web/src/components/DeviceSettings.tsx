// Device Settings inspector tab matching Tether Mac: Display & Accessibility grouped card
// with macOS switches, pop-up selects and ticked sliders, plus collapsible Location, Sound,
// Language & Region and Status Bar sections.

import { Popover } from '@base-ui/react/popover';
import { Loader2, Square, Trash2 } from 'lucide-react';
import { Fragment, useCallback, useContext, useEffect, useMemo, useRef, useState } from 'react';
import type { RefObject } from 'react';
import { SIGNAL_RECHECK_MS } from '../lib/emulatorLink.ts';
import type { NetworkLatencyValue, NetworkSpeedValue } from '../lib/emulatorLink.ts';
import {
  coordinatesMessage,
  CUSTOM_LOCATION,
  formatDecimal,
  LOCATION_PRESETS,
  locationChoice,
  locationGroups,
  locationSummary,
  NO_LOCATION,
  parseDecimal,
  ROUTE_LOCATION,
  ROUTE_SPEED_MESSAGE,
  routeSpeed,
  routeSpeedChoice,
  routeSpeedSegments,
  DEFAULT_ROUTE_SPEED,
  ROUTE_SPEED_PRESETS,
} from '../lib/location.ts';
import { playingRoute, routeStatus, setPlayingRoute } from '../lib/routes.ts';
import type { PlayingRoute } from '../lib/routes.ts';
import { buildStatusBarArgs, parseJSON, replyText } from '../lib/tools.ts';
import { errorMessage } from '../types.ts';
import type { CallTool, Device, MirrorView, RemoteResult } from '../types.ts';
import { DestructiveButton, MacSegmentedControl } from '../ui/MacControls.tsx';
import { MacCollapsibleCard } from '../ui/MacCollapsible.tsx';
import { MacSelect } from '../ui/MacSelect.tsx';
import { MacSlider } from '../ui/MacSlider.tsx';
import { MacSwitch } from '../ui/MacSwitch.tsx';
import { GlassAppearance, GlassControls } from '../ui/WindowGlass.tsx';
import { MacTooltip } from '../ui/MacTooltip.tsx';
import { EmulatorEvents } from './EmulatorEvents.tsx';
import { EmulatorSnapshots } from './EmulatorSnapshots.tsx';
import { BatteryControls, CellularControls, NetworkLinkControls, shown } from './EmulatorSettings.tsx';
import type { EmulatorSetting } from './EmulatorSettings.tsx';
import { Icon } from './Icon.tsx';
import { SimulatorControls } from './SimulatorControls.tsx';
import { SimulationControls } from './SimulationControls.tsx';

interface Coordinates {
  latitude: number;
  longitude: number;
}

interface Setting<T = boolean | string | number> {
  value: T | null;
  supported: boolean;
  reason: string | null;
  choices: string[];
}

interface LocaleState {
  language: string | null;
  region: string | null;
  supported: boolean;
  reason: string | null;
}

interface Snapshot {
  settings: Partial<Record<(typeof DISPLAY_FIELDS)[number][0] | 'volume', Setting>> & {
    location?: Setting<Coordinates>;
    battery_level?: EmulatorSetting<number>;
    charger?: EmulatorSetting<string>;
    battery_status?: EmulatorSetting<string>;
    battery_health?: EmulatorSetting<string>;
    network_speed?: EmulatorSetting<NetworkSpeedValue>;
    network_latency?: EmulatorSetting<NetworkLatencyValue>;
    cellular_data?: EmulatorSetting<string>;
    cellular_voice?: EmulatorSetting<string>;
    signal_strength?: EmulatorSetting<number>;
  };
  locale?: LocaleState;
  liquidGlassTintOnly: boolean;
  readError: string | null;
}

interface DeviceSettingsProps {
  device: Device;
  mirror: MirrorView;
  callTool: CallTool;
  toolNames: ReadonlySet<string>;
}

const DISPLAY_FIELDS = [
  ['appearance', 'Appearance', 'Theme', 'appearance'],
  ['liquid_glass', 'Liquid Glass', 'Liquid Glass', 'liquid-glass'],
  ['color_filter', 'Color Filter', 'Color Correction', 'color-filter'],
  ['text_size', 'Text Size', 'Font Size', 'text-size'],
  ['reduce_motion', 'Reduce Motion', 'Remove Animations', 'motion'],
  ['increase_contrast', 'Increase Contrast', 'High Contrast Text', 'appearance'],
  ['show_borders', 'Show Borders', 'Show Borders', 'borders'],
  ['reduce_transparency', 'Reduce Transparency', 'Reduce Transparency', 'transparency'],
  ['voice_over', 'VoiceOver', 'TalkBack', 'accessibility'],
  ['slow_animations', 'Slow Animations', 'Slow Animations', 'slow-anim'],
] as const;

const ANDROID_ONLY_HIDDEN_FIELDS = new Set([
  'liquid_glass',
  'show_borders',
  'reduce_transparency',
  'voice_over',
]);

const ANDROID_FONT_SCALE_LABELS: Record<string, string> = {
  'extra-small': '80%',
  small: '85%',
  medium: '90%',
  large: '100% (Default)',
  'extra-large': '115%',
  'extra-extra-large': '130%',
  'extra-extra-extra-large': '150%',
  'accessibility-medium': '170%',
  'accessibility-large': '185%',
  'accessibility-extra-large': '200%',
  'accessibility-extra-extra-large': '225%',
  'accessibility-extra-extra-extra-large': '250%',
};

function parseSettings(result: RemoteResult): Snapshot {
  const data = parseJSON(result, 'device settings');
  if (!data?.settings || typeof data.settings !== 'object' || Array.isArray(data.settings)) {
    throw new Error('Tether sent device settings the page cannot read.');
  }
  return data;
}

function optionLabel(choice: string, isAndroid = false, isTextSize = false) {
  if (isAndroid && isTextSize && ANDROID_FONT_SCALE_LABELS[choice]) {
    return ANDROID_FONT_SCALE_LABELS[choice];
  }
  return choice.split('-').map((word) => word.charAt(0).toUpperCase() + word.slice(1)).join(' ');
}

export function DeviceSettings({ device, mirror, callTool, toolNames }: DeviceSettingsProps) {
  const glass = useContext(GlassAppearance) !== null;
  const isAndroid = device.platform === 'android';
  const [state, setState] = useState<Snapshot | null>(null);
  const [busy, setBusy] = useState(true);
  const [status, setStatus] = useState('');
  const [error, setError] = useState('');
  const request = useRef(0);
  const signalCheck = useRef<ReturnType<typeof setTimeout>>(undefined);

  /** Makes a change, if given one, and reads the settings again. True when the change was made. */
  const sync = useCallback(async (tool?: string, args?: Record<string, unknown>) => {
    const current = ++request.current;
    setBusy(true);
    setError('');
    setStatus(tool ? 'Applying change…' : 'Reading device settings…');
    let applied = false;
    try {
      if (tool) {
        replyText(await callTool(tool, args), 'settings reply');
        applied = true;
      }
      if (current !== request.current) return applied;
      const snapshot = parseSettings(await callTool('get_device_settings', { format: 'json' }));
      if (current !== request.current) return applied;
      setState(snapshot);
      setStatus(tool ? 'Settings updated.' : '');
    } catch (failure) {
      if (failure instanceof Error && failure.name === 'StaleReply') return applied;
      if (current === request.current) {
        setStatus('');
        setError(applied ? `Change sent. Refresh failed. ${errorMessage(failure)}` : errorMessage(failure));
      }
    } finally {
      if (current === request.current) setBusy(false);
    }
    return applied;
  }, [callTool]);

  useEffect(() => {
    void sync();
    return () => {
      request.current += 1;
      clearTimeout(signalCheck.current);
    };
  }, [sync]);

  const settings = state?.settings;
  const slowAnimations = settings?.slow_animations?.value;
  const location = state?.settings.location;
  const volume = state?.settings.volume;
  const canChange = toolNames.has('set_device_setting');
  const apply = (setting: string, value: string | number | boolean) => {
    void sync('set_device_setting', { setting, value });
    if (setting === 'signal_strength') {
      clearTimeout(signalCheck.current);
      signalCheck.current = setTimeout(() => void sync(), SIGNAL_RECHECK_MS);
    }
  };

  const visibleDisplayFields = useMemo(() => {
    if (!state) return [];
    return DISPLAY_FIELDS.filter(([key]) => {
      if (isAndroid && ANDROID_ONLY_HIDDEN_FIELDS.has(key)) return false;
      const setting = state.settings[key];
      if (!setting) return false;
      // Match Mac's DeviceSettingsModel: omit controls that are neither supported nor reported.
      return setting.supported || setting.value !== null;
    });
  }, [state, isAndroid]);

  // Keep the location editor outside the sampled controls. Keys let the
  // settings move without dropping a draft when glass changes.
  const utilities = (
    <Fragment key="utilities">
      {device.kind === 'simulator' && (device.platform === 'ios' || device.platform === 'ipadOs') && (
        <SimulatorControls callTool={callTool} toolNames={toolNames} deviceId={device.id}
          slowAnimations={typeof slowAnimations === 'boolean' ? slowAnimations : undefined}
          onSlowAnimationsChange={() => void sync()} />
      )}
      {device.kind === 'emulator' && device.platform === 'android' && (
        <SimulatorControls callTool={callTool} toolNames={toolNames} deviceId={device.id} memoryWarningOnly />
      )}
      <SimulationControls device={device} mirror={mirror} callTool={callTool} toolNames={toolNames} />
    </Fragment>
  );
  const locationCard = location?.supported && (
    <LocationControls
      key="location"
      deviceId={device.id}
      setting={location}
      toolNames={toolNames}
      busy={busy}
      sync={sync}
    />
  );

  return (
    <>
      <div className="flex flex-1 flex-col gap-2.5 min-h-0 overflow-y-auto thin-scroll pb-2">
        {error && (
          <p className="px-2.5 py-1.5 rounded-[8px] bg-error/12 border border-error/25 text-[11.5px] text-error break-words" role="alert">
            {error}
          </p>
        )}
        {!glass && utilities}
        {state?.readError && (
          <p className="px-2.5 py-1.5 rounded-[8px] bg-error/12 border border-error/25 text-[11.5px] text-error break-words">
            {state.readError}
          </p>
        )}
        {!state && busy && (
          <div className="flex items-center justify-center gap-2 py-8 text-[12px] text-secondary">
            <Loader2 className="w-4 h-4 animate-spin text-accent" aria-hidden />
            <span>Reading settings…</span>
          </div>
        )}
        {state && settings && (
          <>
            <GlassControls className="contents">
              {visibleDisplayFields.length > 0 && (
                <section
                  className="mac-card px-2.5 divide-y divide-separator aria-busy:[&_[data-disabled]]:opacity-100"
                  aria-label="Display and Accessibility"
                  aria-busy={busy}
                >
                  {visibleDisplayFields.map(([key, appleLabel, androidLabel, icon]) => {
                    const setting = state.settings[key];
                    return setting && (
                      <SettingRow
                        key={key}
                        icon={icon}
                        label={isAndroid ? androidLabel : appleLabel}
                        setting={setting}
                        editable={canChange}
                        busy={busy}
                        isAndroid={isAndroid}
                        isTextSize={key === 'text_size'}
                        segmented={glass && (key === 'appearance' || (key === 'liquid_glass' && state.liquidGlassTintOnly))}
                        mode={
                          key === 'liquid_glass'
                            ? (state.liquidGlassTintOnly ? 'tint' : 'percent')
                            : key === 'text_size'
                              ? 'choices-slider'
                              : 'auto'
                        }
                        onApply={(value) => apply(key, value)}
                      />
                    );
                  })}
                </section>
              )}

              {volume && (volume.supported || volume.value !== null) && (
                <section className="mac-card px-2.5 aria-busy:[&_[data-disabled]]:opacity-100" aria-label="Sound" aria-busy={busy}>
                  <SettingRow
                    icon="speaker"
                    label={isAndroid ? 'Media Volume' : 'Sound'}
                    setting={volume}
                    editable={canChange}
                    busy={busy}
                    isAndroid={isAndroid}
                    isTextSize={false}
                    mode="percent"
                    onApply={(value) => apply('volume', value)}
                  />
                </section>
              )}
            </GlassControls>
            {glass && locationCard}

            {[settings.battery_level, settings.charger, settings.battery_status, settings.battery_health].some(shown) && (
              <BatteryControls
                level={settings.battery_level}
                charger={settings.charger}
                status={settings.battery_status}
                health={settings.battery_health}
                editable={canChange}
                busy={busy}
                onApply={apply}
              />
            )}

            {[settings.network_speed, settings.network_latency].some(shown) && (
              <NetworkLinkControls
                speed={settings.network_speed}
                latency={settings.network_latency}
                editable={canChange}
                busy={busy}
                onApply={apply}
              />
            )}

            {[settings.cellular_data, settings.cellular_voice, settings.signal_strength].some(shown) && (
              <CellularControls
                data={settings.cellular_data}
                voice={settings.cellular_voice}
                signal={settings.signal_strength}
                editable={canChange}
                busy={busy}
                onApply={apply}
              />
            )}

            {device.kind === 'emulator' && isAndroid && (toolNames.has('incoming_call') || toolNames.has('incoming_sms')) && (
              <EmulatorEvents callTool={callTool} toolNames={toolNames} />
            )}

            {device.kind === 'emulator' && isAndroid && device.state === 'booted' && toolNames.has('list_emulator_snapshots') && (
              <EmulatorSnapshots
                deviceId={device.id}
                callTool={callTool}
                canSave={toolNames.has('save_emulator_snapshot')}
              />
            )}

            {!glass && locationCard}
            {state.locale && state.locale.supported && toolNames.has('set_device_language') && (
              <LocaleControls
                locale={state.locale}
                busy={busy}
                sync={sync}
              />
            )}

            {(toolNames.has('set_status_bar') || toolNames.has('clear_status_bar')) && (
              <StatusBarControls isAndroid={isAndroid} toolNames={toolNames} busy={busy} sync={sync} />
            )}
          </>
        )}
        {glass && (state || !busy) && utilities}
      </div>

      <footer className="inspector-footer flex flex-none items-center gap-2 min-h-[36px] mt-auto -mx-3 pl-3.5 pr-2 py-1 border-t border-separator">
        <span className="inspector-status flex-1 min-w-0 text-[11px] text-secondary break-words" role="status">
          {status}
        </span>
        <MacTooltip label="Refresh Settings" side="top">
          <button
            type="button"
            className="grid place-items-center flex-none w-7 h-7 rounded-full border-0 bg-transparent text-secondary hover:text-primary hover:bg-hover active:bg-pressed disabled:opacity-40 transition-colors"
            aria-label="Refresh Settings"
            disabled={busy}
            onClick={() => void sync()}
          >
            <Icon name="refresh" className={`icon w-3.5 h-3.5 ${busy ? 'animate-spin' : ''}`} />
          </button>
        </MacTooltip>
      </footer>
    </>
  );
}

function SettingLabel({ icon, label }: { icon: string; label: string }) {
  return (
    <span className="inline-flex items-center gap-2 min-w-0" data-lg-ignore="">
      <Icon name={icon} className="icon w-[15px] h-[15px] text-secondary" />
      <span className="text-[12px] text-primary truncate">{label}</span>
    </span>
  );
}

function SettingRow({ icon, label, setting, editable, busy, isAndroid, isTextSize, mode, segmented, onApply }: {
  icon: string;
  label: string;
  setting: Setting;
  editable: boolean;
  busy: boolean;
  isAndroid: boolean;
  isTextSize: boolean;
  mode: 'auto' | 'tint' | 'percent' | 'choices-slider';
  segmented?: boolean;
  onApply: (value: string | number | boolean) => void;
}) {
  const { value, choices } = setting;
  if (!editable || !setting.supported) {
    return (
      <div className="flex items-center justify-between gap-2 min-h-[35px] py-1">
        <SettingLabel icon={icon} label={label} />
        <small
          className="text-[11.5px] text-secondary text-right truncate"
          title={setting.reason ?? undefined}
        >
          {value === null
            ? 'Unavailable'
            : typeof value === 'boolean'
              ? (value ? 'On' : 'Off')
              : optionLabel(String(value), isAndroid, isTextSize)}
        </small>
      </div>
    );
  }
  if (mode === 'percent') {
    const number = typeof value === 'number' ? value : null;
    return (
      <PercentSetting
        key={number ?? 'unknown'}
        icon={icon}
        label={label}
        value={number}
        busy={busy}
        onApply={onApply}
      />
    );
  }
  if (mode === 'choices-slider' && choices.length > 1) {
    return (
      <ChoiceSliderSetting
        key={String(value ?? 'unknown')}
        icon={icon}
        label={label}
        value={value === null ? null : String(value)}
        choices={choices}
        busy={busy}
        isAndroid={isAndroid}
        isTextSize={isTextSize}
        onApply={onApply}
      />
    );
  }
  if (mode === 'tint' || choices.length > 0) {
    const options = (mode === 'tint' ? ['0', '1'] : choices).map((option) => ({
      value: option,
      label: mode === 'tint' ? (option === '0' ? 'Clear' : 'Tinted') : optionLabel(option, isAndroid, isTextSize),
    }));
    const current = value !== null ? String(value) : null;
    const choose = (next: string) => onApply(mode === 'tint' ? Number(next) : next);
    if (segmented && current !== null && options.length === 2 && options.some(item => item.value === current)) {
      return (
        <div className="flex items-center justify-between gap-2 py-1">
          <SettingLabel icon={icon} label={label} />
          <div className="w-[54%] min-w-[120px]">
            <MacSegmentedControl
              ariaLabel={label}
              options={options}
              value={current}
              disabled={busy}
              onChange={(next) => { if (next !== current) choose(next); }}
            />
          </div>
        </div>
      );
    }
    return (
      <div className="flex items-center justify-between gap-2 min-h-[35px] py-1" data-lg-ignore="">
        <SettingLabel icon={icon} label={label} />
        <MacSelect
          variant="inline"
          ariaLabel={label}
          value={current}
          options={options}
          placeholder="Unknown"
          disabled={busy}
          className="max-w-[54%]"
          onValueChange={choose}
        />
      </div>
    );
  }
  return (
    <div className="flex items-center justify-between gap-2 min-h-[35px] py-1">
      <SettingLabel icon={icon} label={label} />
      <MacSwitch
        ariaLabel={label}
        checked={value === true}
        disabled={busy}
        onCheckedChange={(checked) => onApply(checked)}
      />
    </div>
  );
}

function ChoiceSliderSetting({ icon, label, value, choices, busy, isAndroid, isTextSize, onApply }: {
  icon: string;
  label: string;
  value: string | null;
  choices: string[];
  busy: boolean;
  isAndroid: boolean;
  isTextSize: boolean;
  onApply: (value: string) => void;
}) {
  const initialIndex = value !== null ? choices.indexOf(value) : -1;
  const fallbackIndex = Math.floor(choices.length / 3);
  const [index, setIndex] = useState(initialIndex >= 0 ? initialIndex : fallbackIndex);
  const currentChoice = choices[index] ?? choices[0];
  const currentLabel = optionLabel(currentChoice, isAndroid, isTextSize);

  function commit(nextIndex: number) {
    const target = choices[nextIndex];
    if (target && target !== value) onApply(target);
  }

  return (
    <div className="flex items-center justify-between gap-3 min-h-[36px] py-1">
      <SettingLabel icon={icon} label={label} />
      <div className="flex items-center gap-2 w-[48%] min-w-[96px]">
        <MacSlider
          min={0}
          max={choices.length - 1}
          step={1}
          value={index}
          disabled={busy}
          ticks={Math.min(choices.length, 12)}
          ariaLabel={label}
          ariaValueText={currentLabel}
          title={currentLabel}
          className="flex-1"
          onValueChange={setIndex}
          onValueCommitted={commit}
        />
      </div>
    </div>
  );
}

function PercentSetting({ icon, label, value, busy, onApply }: {
  icon: string; label: string; value: number | null; busy: boolean; onApply: (value: number) => void;
}) {
  const initial = value === null ? 0 : Math.round(value * 100);
  const [percent, setPercent] = useState(initial);

  return (
    <div className="flex items-center justify-between gap-3 min-h-[36px] py-1">
      <SettingLabel icon={icon} label={label} />
      <div className="flex items-center gap-2 w-[52%] min-w-[112px]">
        <MacSlider
          min={0}
          max={100}
          step={1}
          value={percent}
          disabled={busy}
          ticks={11}
          ariaLabel={label}
          ariaValueText={`${percent}%`}
          title={`${percent}%`}
          className="flex-1"
          onValueChange={setPercent}
          onValueCommitted={(next) => {
            if (value === null || next !== initial) onApply(next / 100);
          }}
        />
        <span className="min-w-[3.2ch] text-[11px] text-secondary tabular-nums text-right">
          {percent}%
        </span>
      </div>
    </div>
  );
}

function coordinate(text: string | null, limit: number) {
  const number = text?.trim() ? Number(text) : NaN;
  if (!Number.isFinite(number) || Math.abs(number) > limit) throw new Error(`Enter a coordinate between −${limit} and ${limit}.`);
  return number;
}

async function gpxPoints(file: File): Promise<Coordinates[]> {
  const doc = new DOMParser().parseFromString(await file.text(), 'application/xml');
  if (doc.documentElement.localName !== 'gpx') throw new Error('Choose a valid GPX file.');
  const tracks = doc.getElementsByTagNameNS('*', 'trkpt');
  const points = tracks.length ? tracks : doc.getElementsByTagNameNS('*', 'rtept');
  if (points.length < 2 || points.length > 500) throw new Error('Choose a GPX route with 2 to 500 points.');
  return Array.from(points, (point) => ({
    latitude: coordinate(point.getAttribute('lat'), 90),
    longitude: coordinate(point.getAttribute('lon'), 180),
  }));
}

function LocationControls({ deviceId, setting, toolNames, busy, sync }: {
  deviceId: string; setting: Setting<Coordinates>; toolNames: ReadonlySet<string>; busy: boolean;
  sync: (tool: string, args?: Record<string, unknown>) => Promise<boolean>;
}) {
  const [latitude, setLatitude] = useState(setting.value ? formatDecimal(setting.value.latitude) : '');
  const [longitude, setLongitude] = useState(setting.value ? formatDecimal(setting.value.longitude) : '');
  const [speed, setSpeed] = useState(DEFAULT_ROUTE_SPEED);
  const [editingRoute, setEditingRoute] = useState(false);
  const placeRow = useRef<HTMLDivElement>(null);
  const [parsing, setParsing] = useState(false);
  const [error, setError] = useState('');
  const [route, setRoute] = useState(() => playingRoute(deviceId));
  const latitudeField = useRef<HTMLInputElement>(null);
  const routeField = useRef<HTMLInputElement>(null);
  const fileRead = useRef(0);
  useEffect(() => () => { fileRead.current += 1; }, []);
  // A new place from the device fills the fields. The card stays as it is, open or closed.
  const place = setting.value;
  useEffect(() => {
    if (!place) return;
    setLatitude(formatDecimal(place.latitude));
    setLongitude(formatDecimal(place.longitude));
  }, [place?.latitude, place?.longitude]);

  function noteRoute(next: PlayingRoute | null) {
    setPlayingRoute(deviceId, next);
    setRoute(next);
  }

  async function clearLocation() {
    setError('');
    if (!await sync('clear_location')) return;
    noteRoute(null);
    setLatitude('');
    setLongitude('');
  }
  const canSet = setting.supported && toolNames.has('set_location');
  const canClear = setting.supported && toolNames.has('clear_location');
  const canPlay = setting.supported && toolNames.has('play_route');
  const locked = busy || parsing;

  const routeName = route?.name ?? null;
  const choice = locationChoice(setting.value, routeName);
  const places = locationGroups(choice, routeName, { set: canSet, clear: canClear, play: canPlay });
  const summary = setting.supported ? locationSummary(setting.value, routeName) : 'Unavailable';

  // A preset is set at once; the two that need more are filled in below.
  async function choosePlace(next: string) {
    setError('');
    if (next === NO_LOCATION) return clearLocation();
    if (next === CUSTOM_LOCATION) {
      requestAnimationFrame(() => latitudeField.current?.focus());
      return;
    }
    if (next === ROUTE_LOCATION) {
      setEditingRoute(true);
      return;
    }
    const preset = LOCATION_PRESETS.find(({ name }) => name === next);
    if (!preset) return;
    if (!await sync('set_location', { latitude: preset.latitude, longitude: preset.longitude })) return;
    noteRoute(null);
    setLatitude(formatDecimal(preset.latitude));
    setLongitude(formatDecimal(preset.longitude));
  }

  async function playRoute(file: File) {
    const current = ++fileRead.current;
    setParsing(true);
    setError('');
    try {
      const points = await gpxPoints(file);
      if (fileRead.current !== current) return;
      const kilometresPerHour = routeSpeed(speed);
      if (kilometresPerHour === null) {
        setError(ROUTE_SPEED_MESSAGE);
        return;
      }
      if (!await sync('play_route', { points, speed: kilometresPerHour / 3.6 })) return;
      noteRoute({ name: file.name, points: points.length, speed: kilometresPerHour });
    } catch (failure) {
      if (fileRead.current === current) setError(errorMessage(failure));
    } finally {
      if (fileRead.current === current) setParsing(false);
    }
  }

  return (
    <MacCollapsibleCard
      ariaLabelledBy="location-settings"
      icon={<Icon name="location" className="icon w-[15px] h-[15px]" />}
      title="Location"
      summary={summary}
    >
      {!setting.supported && (
        <p className="text-[11.5px] text-secondary">{setting.reason ?? 'Location is unavailable.'}</p>
      )}
      {places.length > 0 && (
        <div ref={placeRow} className="flex items-center justify-between gap-2">
          <span className="text-[11px] font-medium text-secondary">Place</span>
          <MacSelect
            id="location-preset"
            variant="boxed"
            ariaLabel="Place"
            value={choice}
            groups={places}
            disabled={locked}
            className="w-[168px]"
            onValueChange={(next) => void choosePlace(next)}
          />
        </div>
      )}
      {canSet && (
        <form
          className="flex flex-col gap-2"
          onSubmit={(event) => {
            event.preventDefault();
            const problem = coordinatesMessage(latitude, longitude);
            setError(problem ?? '');
            if (problem) return;
            void sync('set_location', { latitude: parseDecimal(latitude), longitude: parseDecimal(longitude) })
              .then((set) => { if (set) noteRoute(null); });
          }}
        >
          <div className="grid grid-cols-2 gap-1.5">
            <label className="flex flex-col gap-1 text-[11px] text-secondary">
              Latitude
              <input
                ref={latitudeField}
                type="text"
                inputMode="decimal"
                autoComplete="off"
                spellCheck={false}
                className="mac-input tabular-nums"
                placeholder="37.7749"
                value={latitude}
                disabled={locked}
                onChange={(event) => setLatitude(event.target.value)}
              />
            </label>
            <label className="flex flex-col gap-1 text-[11px] text-secondary">
              Longitude
              <input
                type="text"
                inputMode="decimal"
                autoComplete="off"
                spellCheck={false}
                className="mac-input tabular-nums"
                placeholder="-122.4194"
                value={longitude}
                disabled={locked}
                onChange={(event) => setLongitude(event.target.value)}
              />
            </label>
          </div>
          <div className="flex items-center gap-1.5">
            <button type="submit" className="push-button small primary flex-1" disabled={locked}>
              Set Location
            </button>
            {canClear && (
              <MacTooltip label="Clear Location">
                <DestructiveButton icon={Trash2} className="small"
                  aria-label="Clear Location"
                  disabled={locked}
                  onClick={() => void clearLocation()}
                >
                  Clear
                </DestructiveButton>
              </MacTooltip>
            )}
          </div>
        </form>
      )}

      {canPlay && (
        <RouteEditor
          open={editingRoute}
          onOpenChange={setEditingRoute}
          anchor={placeRow}
          speed={speed}
          onSpeedChange={setSpeed}
          disabled={locked}
          fileField={routeField}
          onChooseFile={(file) => {
            setEditingRoute(false);
            void playRoute(file);
          }}
        />
      )}
      {route && (
        <div className="flex items-center gap-1.5">
          <span id="route-status" className="flex-1 min-w-0 text-[11px] text-secondary break-words" role="status">
            {routeStatus(route)}
          </span>
          {canClear && (
            <MacTooltip label="Stops the route and gives the device its own location back">
              <button type="button" id="route-stop" className="push-button small" disabled={locked}
                onClick={() => void clearLocation()}>
                <Square className="w-3 h-3 fill-current" strokeWidth={2} aria-hidden />
                Stop
              </button>
            </MacTooltip>
          )}
        </div>
      )}
      {!canSet && canClear && (
        <DestructiveButton icon={Trash2} className="small" disabled={locked} onClick={() => void clearLocation()}>
          Clear Location
        </DestructiveButton>
      )}
      {error && <p className="text-[11.5px] text-error break-words" role="alert">{error}</p>}
    </MacCollapsibleCard>
  );
}

/**
 * The route speed and the file chooser, shown from the Place pop-up's GPX Route…, as on the Mac:
 * choosing a file plays it at once.
 */
function RouteEditor({ open, onOpenChange, anchor, speed, onSpeedChange, disabled, fileField, onChooseFile }: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  anchor: RefObject<HTMLDivElement | null>;
  speed: string;
  onSpeedChange: (speed: string) => void;
  disabled: boolean;
  fileField: RefObject<HTMLInputElement | null>;
  onChooseFile: (file: File) => void;
}) {
  const valid = routeSpeed(speed) !== null;
  return (
    <>
      <input
        ref={fileField}
        id="route-file"
        type="file"
        className="visually-hidden"
        tabIndex={-1}
        aria-hidden="true"
        accept=".gpx,application/gpx+xml"
        onChange={(event) => {
          const file = event.target.files?.[0];
          event.target.value = '';
          if (file) onChooseFile(file);
        }}
      />
      <Popover.Root open={open} onOpenChange={onOpenChange} modal={false}>
        <Popover.Portal>
          <Popover.Positioner anchor={anchor} side="left" align="start" sideOffset={8} className="z-50 outline-none">
            <Popover.Popup
              id="route-editor"
              aria-labelledby="route-editor-title"
              className="mac-popover w-[260px] p-3.5 flex flex-col gap-2.5 outline-none"
            >
              <h3 id="route-editor-title" className="text-[13px] font-semibold text-primary">GPX Route</h3>
              <p className="text-[12px] leading-snug text-secondary">
                The device moves along the file’s track or route at this speed.
              </p>
              <MacSegmentedControl
                ariaLabel="Preset"
                value={routeSpeedChoice(speed)}
                options={routeSpeedSegments(speed)}
                onChange={(name) => {
                  const preset = ROUTE_SPEED_PRESETS.find((entry) => entry.name === name);
                  if (preset) onSpeedChange(formatDecimal(preset.kilometresPerHour));
                }}
              />
              <form
                className="flex flex-col gap-2.5"
                onSubmit={(event) => {
                  event.preventDefault();
                  if (valid) fileField.current?.click();
                }}
              >
                <label className="flex items-center gap-1 text-[12px] text-primary">
                  Speed
                  <input
                    id="route-speed"
                    type="text"
                    inputMode="decimal"
                    autoComplete="off"
                    spellCheck={false}
                    className="mac-input tabular-nums text-right w-[64px]"
                    aria-label="Speed"
                    aria-invalid={!valid}
                    value={speed}
                    onChange={(event) => onSpeedChange(event.target.value)}
                  />
                  <span className="text-secondary">km/h</span>
                </label>
                {!valid && <p className="text-[11px] text-error" role="alert">{ROUTE_SPEED_MESSAGE}</p>}
                <div className="flex justify-end">
                  <button type="submit" id="route-choose-file" className="push-button small primary" disabled={disabled || !valid}>
                    Choose File…
                  </button>
                </div>
              </form>
            </Popover.Popup>
          </Popover.Positioner>
        </Popover.Portal>
      </Popover.Root>
    </>
  );
}

const LOCALE_PRESETS: readonly [string, string, string][] = [
  ['en', 'US', 'English (US)'],
  ['en', 'GB', 'English (UK)'],
  ['vi', 'VN', 'Vietnamese (VN)'],
  ['ja', 'JP', 'Japanese (JP)'],
  ['fr', 'FR', 'French (FR)'],
  ['de', 'DE', 'German (DE)'],
  ['es', 'ES', 'Spanish (ES)'],
  ['ar', 'SA', 'Arabic (RTL)'],
  ['zh-Hans', 'CN', 'Chinese (Simplified)'],
];

function LocaleControls({ locale, busy, sync }: {
  locale: LocaleState;
  busy: boolean;
  sync: (tool: string, args?: Record<string, unknown>) => Promise<boolean>;
}) {
  const [language, setLanguage] = useState(locale.language ?? '');
  const [region, setRegion] = useState(locale.region ?? '');
  useEffect(() => {
    setLanguage(locale.language ?? '');
    setRegion(locale.region ?? '');
  }, [locale.language, locale.region]);
  const presetOptions = useMemo(
    () => LOCALE_PRESETS.map(([lang, reg, label]) => ({ value: `${lang}|${reg}`, label })),
    [],
  );
  const currentPreset = useMemo(() => {
    const candidate = `${language}|${region}`;
    return presetOptions.some((opt) => opt.value === candidate) ? candidate : null;
  }, [language, region, presetOptions]);

  const summary = !locale.supported
    ? 'Unavailable'
    : [locale.language, locale.region].filter(Boolean).join('-') || 'Default';

  return (
    <MacCollapsibleCard
      ariaLabelledBy="locale-settings"
      icon={<Icon name="globe" className="icon w-[15px] h-[15px]" />}
      title="Language & Region"
      summary={summary}
    >
      {!locale.supported ? (
        <p className="text-[11.5px] text-secondary">
          {locale.reason ?? 'Language cannot be changed on this device.'}
        </p>
      ) : (
        <form
          className="flex flex-col gap-2"
          onSubmit={(event) => {
            event.preventDefault();
            const args: Record<string, unknown> = {};
            if (language.trim()) args.language = language.trim();
            if (region.trim()) args.region = region.trim();
            if (Object.keys(args).length > 0) void sync('set_device_language', args);
          }}
        >
          <div className="flex items-center justify-between gap-2">
            <span className="text-[11.5px] text-secondary">Preset</span>
            <MacSelect
              variant="boxed"
              ariaLabel="Language preset"
              value={currentPreset}
              options={presetOptions}
              placeholder="Choose preset…"
              disabled={busy}
              className="w-[156px]"
              onValueChange={(next) => {
                const [lang, reg] = next.split('|');
                if (lang) setLanguage(lang);
                if (reg) setRegion(reg);
              }}
            />
          </div>
          <div className="grid grid-cols-2 gap-1.5">
            <label className="flex flex-col gap-1 text-[11px] text-secondary">
              Language
              <input
                type="text"
                className="mac-input"
                placeholder="en, vi, ja"
                spellCheck={false}
                value={language}
                disabled={busy}
                onChange={(event) => setLanguage(event.target.value)}
              />
            </label>
            <label className="flex flex-col gap-1 text-[11px] text-secondary">
              Region
              <input
                type="text"
                className="mac-input"
                placeholder="US, VN, JP"
                spellCheck={false}
                value={region}
                disabled={busy}
                onChange={(event) => setRegion(event.target.value)}
              />
            </label>
          </div>
          <button
            type="submit"
            className="push-button small primary w-full"
            disabled={busy || (!language.trim() && !region.trim())}
          >
            Apply Language
          </button>
        </form>
      )}
    </MacCollapsibleCard>
  );
}

const DATA_NETWORK_OPTIONS = [
  { value: '', label: 'Unchanged' },
  { value: 'hide', label: 'Hide' },
  { value: 'wifi', label: 'Wi-Fi' },
  { value: '3g', label: '3G' },
  { value: '4g', label: '4G' },
  { value: 'lte', label: 'LTE' },
  { value: 'lte-a', label: 'LTE-A' },
  { value: 'lte+', label: 'LTE+' },
  { value: '5g', label: '5G' },
  { value: '5g+', label: '5G+' },
  { value: '5g-uwb', label: '5G UWB' },
] as const;

const WIFI_BAR_OPTIONS = [
  { value: '', label: 'Unchanged' },
  { value: '0', label: '0 bars' },
  { value: '1', label: '1 bar' },
  { value: '2', label: '2 bars' },
  { value: '3', label: '3 (Full)' },
] as const;

const CELLULAR_BAR_OPTIONS = [
  { value: '', label: 'Unchanged' },
  { value: '0', label: '0 bars' },
  { value: '1', label: '1 bar' },
  { value: '2', label: '2 bars' },
  { value: '3', label: '3 bars' },
  { value: '4', label: '4 (Full)' },
] as const;

const BATTERY_STATE_OPTIONS = [
  { value: '', label: 'Unchanged' },
  { value: 'charged', label: 'Charged' },
  { value: 'charging', label: 'Charging' },
  { value: 'discharging', label: 'Discharging' },
] as const;

function StatusBarControls({ isAndroid, toolNames, busy, sync }: {
  isAndroid: boolean;
  toolNames: ReadonlySet<string>;
  busy: boolean;
  sync: (tool: string, args?: Record<string, unknown>) => Promise<unknown>;
}) {
  const [time, setTime] = useState('9:41');
  const [dataNetwork, setDataNetwork] = useState('');
  const [wifiBars, setWifiBars] = useState('');
  const [cellularBars, setCellularBars] = useState('');
  const [operatorName, setOperatorName] = useState('');
  const [batteryLevel, setBatteryLevel] = useState('');
  const [batteryState, setBatteryState] = useState('');
  const canSet = toolNames.has('set_status_bar');
  const canClear = toolNames.has('clear_status_bar');

  return (
    <MacCollapsibleCard
      ariaLabelledBy="status-bar-settings"
      icon={<Icon name="status-bar" className="icon w-[15px] h-[15px]" />}
      title={isAndroid ? 'Status Bar (Demo Mode)' : 'Status Bar'}
      action={canSet ? (
        <MacTooltip label={isAndroid ? 'Apply Android System UI Demo Mode 9:41 preset' : 'Apply Apple’s 9:41 screenshot preset'}>
          <button
            type="button"
            className="push-button small"
            disabled={busy}
            onClick={() => void sync('set_status_bar', { clean: true })}
          >
            Clean 9:41
          </button>
        </MacTooltip>
      ) : undefined}
    >
      {canSet && (
        <form
          className="flex flex-col gap-2"
          onSubmit={(event) => {
            event.preventDefault();
            const args: Record<string, unknown> = buildStatusBarArgs({
              time, dataNetwork, wifiBars, cellularBars, operatorName, batteryLevel, batteryState,
            });
            if (Object.keys(args).length > 0) void sync('set_status_bar', args);
          }}
        >
          <div className="grid grid-cols-2 gap-1.5">
            <label className="flex flex-col gap-1 text-[11px] text-secondary">
              Time
              <input
                type="text"
                className="mac-input tabular-nums"
                placeholder="9:41"
                value={time}
                disabled={busy}
                onChange={(event) => setTime(event.target.value)}
              />
            </label>
            <label className="flex flex-col gap-1 text-[11px] text-secondary">
              Battery (%)
              <input
                type="number"
                className="mac-input tabular-nums"
                min={0}
                max={100}
                step={1}
                placeholder="0–100"
                value={batteryLevel}
                disabled={busy}
                onChange={(event) => setBatteryLevel(event.target.value)}
              />
            </label>
          </div>

          <div className="grid grid-cols-2 gap-1.5">
            <div className="flex flex-col gap-1 text-[11px] text-secondary">
              <span>Network</span>
              <MacSelect
                variant="boxed"
                ariaLabel="Data network"
                value={dataNetwork}
                options={DATA_NETWORK_OPTIONS}
                disabled={busy}
                onValueChange={setDataNetwork}
              />
            </div>
            <div className="flex flex-col gap-1 text-[11px] text-secondary">
              <span>Battery State</span>
              <MacSelect
                variant="boxed"
                ariaLabel="Battery state"
                value={batteryState}
                options={BATTERY_STATE_OPTIONS}
                disabled={busy}
                onValueChange={setBatteryState}
              />
            </div>
          </div>

          <div className="grid grid-cols-2 gap-1.5">
            <div className="flex flex-col gap-1 text-[11px] text-secondary">
              <span>Wi-Fi Bars</span>
              <MacSelect
                variant="boxed"
                ariaLabel="Wi-Fi bars"
                value={wifiBars}
                options={WIFI_BAR_OPTIONS}
                disabled={busy}
                onValueChange={setWifiBars}
              />
            </div>
            <div className="flex flex-col gap-1 text-[11px] text-secondary">
              <span>Cellular Bars</span>
              <MacSelect
                variant="boxed"
                ariaLabel="Cellular bars"
                value={cellularBars}
                options={CELLULAR_BAR_OPTIONS}
                disabled={busy}
                onValueChange={setCellularBars}
              />
            </div>
          </div>

          {!isAndroid && (
            <label className="flex flex-col gap-1 text-[11px] text-secondary">
              Carrier
              <input
                type="text"
                className="mac-input"
                placeholder="Optional"
                value={operatorName}
                disabled={busy}
                onChange={(event) => setOperatorName(event.target.value)}
              />
            </label>
          )}

          <div className="flex items-center gap-1.5 pt-0.5">
            <button type="submit" className="push-button small primary flex-1" disabled={busy}>
              Apply
            </button>
            {canClear && (
              <DestructiveButton icon={Trash2} className="small"
                disabled={busy}
                onClick={() => void sync('clear_status_bar')}
              >
                Clear
              </DestructiveButton>
            )}
          </div>
        </form>
      )}
    </MacCollapsibleCard>
  );
}
