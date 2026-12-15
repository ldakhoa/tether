// App actions tab: send push notifications (with saved payload presets), grant/revoke/reset
// app permissions, and relaunch an app in a custom language, locale and time zone.

import { Bell, BookmarkPlus, Clock, Globe, RotateCw, Send, ShieldCheck, Trash2 } from 'lucide-react';
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import type { DragEvent } from 'react';
import { COMMON_TIME_ZONES } from '../lib/deviceSimulation.ts';
import { parsePermissions } from '../lib/simulatorTools.ts';
import type { PermissionEntry } from '../lib/simulatorTools.ts';
import { buildPushPayload, replyText } from '../lib/tools.ts';
import type { InstalledAppEntry } from '../lib/tools.ts';
import { canInspectNotifications, defaultTarget, parseForegroundApp, payloadTarget, readPayloadFile, targetAppGroups } from '../lib/apps.ts';
import { errorMessage } from '../types.ts';
import type { CallTool, Device } from '../types.ts';
import { MacSection, MacSegmentedControl } from '../ui/MacControls.tsx';
import { MacSelect } from '../ui/MacSelect.tsx';
import { MacTooltip } from '../ui/MacTooltip.tsx';
import { forPeople } from '../lib/wording.ts';
import { NotificationsView } from './NotificationsView.tsx';

interface AppActionsProps {
  device: Device;
  apps: InstalledAppEntry[];
  callTool: CallTool;
  toolNames: ReadonlySet<string>;
}

interface SavedPayload {
  id: string;
  name: string;
  json: string;
}

const SAVED_PAYLOADS_KEY = 'tether.remote.savedPushPayloads';

function readSavedPayloads(): SavedPayload[] {
  try {
    const raw = localStorage.getItem(SAVED_PAYLOADS_KEY);
    if (!raw) return [];
    const parsed = JSON.parse(raw);
    if (!Array.isArray(parsed)) return [];
    return parsed.filter(
      (item): item is SavedPayload =>
        Boolean(item && typeof item === 'object' && typeof item.id === 'string' && typeof item.name === 'string' && typeof item.json === 'string'),
    );
  } catch {
    return [];
  }
}

function writeSavedPayloads(items: SavedPayload[]) {
  try {
    localStorage.setItem(SAVED_PAYLOADS_KEY, JSON.stringify(items));
  } catch {
    // Storage unavailable or full.
  }
}

const PERMISSION_SERVICES = [
  { value: 'all', label: 'All Services' },
  { value: 'photos', label: 'Photos' },
  { value: 'photos-add', label: 'Photos (Add Only)' },
  { value: 'location', label: 'Location (While Using)' },
  { value: 'location-always', label: 'Location (Always)' },
  { value: 'contacts', label: 'Contacts' },
  { value: 'contacts-limited', label: 'Contacts (Limited)' },
  { value: 'calendar', label: 'Calendar' },
  { value: 'reminders', label: 'Reminders' },
  { value: 'microphone', label: 'Microphone' },
  { value: 'motion', label: 'Motion & Fitness' },
  { value: 'siri', label: 'Siri' },
] as const;

const SIMULATOR_PERMISSION_SERVICES = [
  { value: 'camera', label: 'Camera' },
  { value: 'notifications', label: 'Notifications' },
  { value: 'notifications-critical', label: 'Critical Notifications' },
  { value: 'photos-limited', label: 'Photos (Limited)' },
  { value: 'speech', label: 'Speech Recognition' },
  { value: 'face-id', label: 'Face ID' },
  { value: 'user-tracking', label: 'User Tracking' },
  { value: 'home-kit', label: 'HomeKit' },
] as const;

const PUSH_MODES = [
  { value: 'form', label: 'Quick Form' },
  { value: 'json', label: 'Raw JSON' },
] as const;

const RELAUNCH_LOCALES = [
  { value: 'device', label: 'Device Default', language: '', locale: '' },
  { value: 'en|en_US', label: 'English (US)', language: 'en', locale: 'en_US' },
  { value: 'en|en_GB', label: 'English (UK)', language: 'en', locale: 'en_GB' },
  { value: 'vi|vi_VN', label: 'Vietnamese (VN)', language: 'vi', locale: 'vi_VN' },
  { value: 'ja|ja_JP', label: 'Japanese (JP)', language: 'ja', locale: 'ja_JP' },
  { value: 'ar|ar_SA', label: 'Arabic (RTL)', language: 'ar', locale: 'ar_SA' },
  { value: 'fr|fr_FR', label: 'French (FR)', language: 'fr', locale: 'fr_FR' },
  { value: 'de|de_DE', label: 'German (DE)', language: 'de', locale: 'de_DE' },
  { value: 'es|es_ES', label: 'Spanish (ES)', language: 'es', locale: 'es_ES' },
  { value: 'zh-Hans|zh_CN', label: 'Chinese (Simplified)', language: 'zh-Hans', locale: 'zh_CN' },
  { value: 'other', label: 'Other…', language: '', locale: '' },
] as const;

const RELAUNCH_TIME_ZONES = [{ value: '', label: 'Device Default' }, ...COMMON_TIME_ZONES];

const CUSTOM_BUNDLE = '__custom__';
const ALL_APPS = '__all__';

const DEFAULT_RAW_PAYLOAD = JSON.stringify(
  { aps: { alert: { title: 'Hello', body: 'Test notification from Tether' }, sound: 'default' } },
  null,
  2,
);

export function AppActions({ device, apps, callTool, toolNames }: AppActionsProps) {
  const isAndroid = device.platform === 'android';
  const canPush = !isAndroid && toolNames.has('send_push_notification');
  const canPermission = toolNames.has('set_app_permission');
  const canListPermissions = device.kind === 'simulator' && toolNames.has('list_app_permissions');
  const canRelaunch = toolNames.has('launch_app');
  const suggested = useSuggestedTarget(apps, callTool, toolNames.has('get_foreground_app'));
  const [notificationsFor, setNotificationsFor] = useState<InstalledAppEntry | null>(null);
  const canInspect = canInspectNotifications(device, toolNames);

  return (
    <>
      {canInspect && notificationsFor && (
        <NotificationsView device={device} app={notificationsFor} callTool={callTool} toolNames={toolNames}
          onDone={() => setNotificationsFor(null)} />
      )}
      <div className="flex flex-1 flex-col gap-3.5 min-h-0 overflow-y-auto thin-scroll pb-3" hidden={canInspect && Boolean(notificationsFor)}>
        {canPush && <PushNotificationCard apps={apps} suggested={suggested} callTool={callTool}
          onNotifications={canInspect ? setNotificationsFor : undefined} />}
        {(canPermission || canListPermissions) && (
          <PermissionsCard isAndroid={isAndroid} isSimulator={device.kind === 'simulator'} apps={apps}
            suggested={suggested} callTool={callTool} canChange={canPermission} canList={canListPermissions} />
        )}
        {canRelaunch && (
          <RelaunchCard isAndroid={isAndroid} apps={apps} suggested={suggested} callTool={callTool} />
        )}
      </div>
    </>
  );
}

/**
 * The app the cards start on until the person chooses another: the one in front, as on the Mac.
 * Empty while the apps and the device's answer are not in yet.
 */
function useSuggestedTarget(apps: InstalledAppEntry[], callTool: CallTool, canAsk: boolean): string {
  const [suggested, setSuggested] = useState('');
  const loaded = apps.length > 0;
  useEffect(() => {
    if (!loaded || suggested) return undefined;
    let current = true;
    async function ask() {
      let foreground: string | null = null;
      if (canAsk) {
        try {
          foreground = parseForegroundApp(replyText(await callTool('get_foreground_app'), 'foreground app'));
        } catch {
          // A device that cannot say, which leaves the first of the developer's apps.
        }
      }
      if (current) setSuggested(defaultTarget(apps, foreground) ?? '');
    }
    void ask();
    return () => {
      current = false;
    };
  }, [apps, loaded, suggested, callTool, canAsk]);
  return suggested;
}

interface CardApps {
  apps: InstalledAppEntry[];
  suggested: string;
  callTool: CallTool;
}

function PushNotificationCard({ apps, suggested, callTool, onNotifications }: CardApps & {
  onNotifications?: (app: InstalledAppEntry) => void;
}) {
  const [chosenBundle, setSelectedBundle] = useState<string | null>(null);
  const selectedBundle = chosenBundle ?? suggested;
  const [customBundle, setCustomBundle] = useState('');
  const [mode, setMode] = useState<'form' | 'json'>('form');
  const [title, setTitle] = useState('Hello');
  const [body, setBody] = useState('Test notification from Tether');
  const [badge, setBadge] = useState('');
  const [sound, setSound] = useState('default');
  const [rawJson, setRawJson] = useState(DEFAULT_RAW_PAYLOAD);
  const [savedPayloads, setSavedPayloads] = useState<SavedPayload[]>(() => readSavedPayloads());
  const [selectedPresetId, setSelectedPresetId] = useState<string | null>(null);
  const [savingPreset, setSavingPreset] = useState(false);
  const [presetName, setPresetName] = useState('');
  const [busy, setBusy] = useState(false);
  const [status, setStatus] = useState('');
  const [error, setError] = useState('');

  /** What was said about the app chosen before does not hold for another. */
  function forget() {
    setStatus('');
    setError('');
  }
  function chooseApp(value: string) {
    setSelectedBundle(value);
    forget();
  }
  function typeBundle(value: string) {
    setCustomBundle(value);
    forget();
  }

  const fileInput = useRef<HTMLInputElement>(null);
  const [dropTarget, setDropTarget] = useState(false);

  /** Puts a payload in the editor and chooses the installed app it names, as the Mac does. */
  function putPayload(json: string) {
    setRawJson(json);
    setMode('json');
    const named = payloadTarget(json, apps);
    if (named) setSelectedBundle(named);
  }

  async function openFile(file: File | undefined) {
    if (!file || busy) return;
    forget();
    try {
      putPayload(await readPayloadFile(file));
      setSelectedPresetId(null);
    } catch (failure) {
      setError(errorMessage(failure));
    }
  }

  function dragFile(event: DragEvent<HTMLDivElement>) {
    if (!event.dataTransfer.types.includes('Files')) return;
    event.preventDefault();
    event.dataTransfer.dropEffect = 'copy';
    setDropTarget(true);
  }

  function dropFile(event: DragEvent<HTMLDivElement>) {
    if (!event.dataTransfer.types.includes('Files')) return;
    event.preventDefault();
    setDropTarget(false);
    void openFile(event.dataTransfer.files[0]);
  }

  const rawMode = mode === 'json';
  const bundleId = selectedBundle === CUSTOM_BUNDLE ? customBundle.trim() : selectedBundle;
  const target = onNotifications && apps.find((app) => app.bundleId === bundleId);

  const appGroups = useMemo(
    () => targetAppGroups(apps, [{ value: CUSTOM_BUNDLE, label: 'Custom Bundle ID…' }]),
    [apps],
  );

  const savedOptions = useMemo(
    () => savedPayloads.map((item) => ({ value: item.id, label: item.name })),
    [savedPayloads],
  );

  function currentPayloadObject(): Record<string, unknown> {
    if (rawMode) {
      const parsed = JSON.parse(rawJson);
      if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) {
        throw new Error('The payload must be a JSON object.');
      }
      return parsed as Record<string, unknown>;
    }
    return buildPushPayload({ title, body, badge, sound });
  }

  function handleSavePreset() {
    const trimmed = presetName.trim();
    if (!trimmed) return;
    setError('');
    try {
      const json = JSON.stringify(currentPayloadObject(), null, 2);
      const entry: SavedPayload = { id: `${Date.now()}`, name: trimmed, json };
      const next = [entry, ...savedPayloads];
      setSavedPayloads(next);
      writeSavedPayloads(next);
      setSelectedPresetId(entry.id);
      setPresetName('');
      setSavingPreset(false);
      setStatus(`Saved “${trimmed}”.`);
    } catch (failure) {
      setError(errorMessage(failure));
    }
  }

  function handleSelectPreset(id: string) {
    const preset = savedPayloads.find((item) => item.id === id);
    if (!preset) return;
    setSelectedPresetId(id);
    putPayload(preset.json);
  }

  function handleDeletePreset() {
    if (!selectedPresetId) return;
    const next = savedPayloads.filter((item) => item.id !== selectedPresetId);
    setSavedPayloads(next);
    writeSavedPayloads(next);
    setSelectedPresetId(null);
  }

  async function handleSubmit(event: React.FormEvent) {
    event.preventDefault();
    setError('');
    setStatus('');
    let payload: Record<string, unknown>;
    try {
      payload = currentPayloadObject();
    } catch (failure) {
      setError(errorMessage(failure));
      return;
    }

    const args: Record<string, unknown> = { payload };
    if (bundleId) args.bundle_id = bundleId;

    setBusy(true);
    setStatus('Sending notification…');
    try {
      const text = replyText(await callTool('send_push_notification', args), 'push reply');
      setStatus(forPeople(text.trim()) || 'Notification sent.');
    } catch (failure) {
      setStatus('');
      setError(errorMessage(failure));
    } finally {
      setBusy(false);
    }
  }

  return (
    <MacSection
      title="Push Notification"
      titleId="push-heading"
      action={(
        <MacTooltip label="Save current payload as preset">
          <button
            type="button"
            className="grid place-items-center w-5 h-5 rounded-[5px] text-secondary hover:text-primary hover:bg-hover transition-colors"
            aria-label="Save payload preset"
            onClick={() => setSavingPreset((prev) => !prev)}
          >
            <BookmarkPlus className="w-3.5 h-3.5" strokeWidth={1.85} aria-hidden />
          </button>
        </MacTooltip>
      )}
    >
      <div
        className={`flex flex-col gap-2.5 p-2.5 rounded-[inherit] ${dropTarget ? 'ring-2 ring-inset ring-accent' : ''}`}
        onDragOver={dragFile}
        onDragLeave={() => setDropTarget(false)}
        onDrop={dropFile}
      >
        <MacSegmentedControl
          value={mode}
          options={PUSH_MODES}
          ariaLabel="Payload editor mode"
          onChange={setMode}
        />

        {savingPreset && (
          <div className="flex items-center gap-1.5">
            <input
              type="text"
              className="mac-input flex-1"
              placeholder="Preset name…"
              value={presetName}
              onChange={(event) => setPresetName(event.target.value)}
              onKeyDown={(event) => {
                if (event.key === 'Enter') {
                  event.preventDefault();
                  handleSavePreset();
                } else if (event.key === 'Escape') {
                  setSavingPreset(false);
                }
              }}
            />
            <button
              type="button"
              className="push-button small primary"
              disabled={!presetName.trim()}
              onClick={handleSavePreset}
            >
              Save
            </button>
          </div>
        )}

        {savedPayloads.length > 0 && (
          <div className="flex items-center gap-1.5">
            <MacSelect
              variant="boxed"
              ariaLabel="Saved payloads"
              placeholder="Saved payloads…"
              value={selectedPresetId}
              options={savedOptions}
              align="start"
              className="flex-1"
              onValueChange={handleSelectPreset}
            />
            {selectedPresetId && (
              <MacTooltip label="Delete saved preset">
                <button
                  type="button"
                  aria-label="Delete saved preset"
                  onClick={handleDeletePreset}
                  className="grid place-items-center flex-none w-[26px] h-[26px] rounded-[7px] text-secondary hover:text-error hover:bg-hover transition-colors"
                >
                  <Trash2 className="w-3.5 h-3.5" strokeWidth={1.85} aria-hidden />
                </button>
              </MacTooltip>
            )}
          </div>
        )}

        <form className="flex flex-col gap-2" onSubmit={handleSubmit}>
          <div className="flex flex-col gap-1">
            <span className="text-[11px] text-secondary">Target App</span>
            <MacSelect
              variant="boxed"
              ariaLabel="Target App"
              value={selectedBundle}
              groups={appGroups}
              placeholder="Choose an app…"
              disabled={busy}
              align="start"
              className="w-full"
              onValueChange={chooseApp}
            />
          </div>

          {selectedBundle === CUSTOM_BUNDLE && (
            <label className="flex flex-col gap-1 text-[11px] text-secondary">
              Bundle ID
              <input
                type="text"
                className="mac-input font-mono text-[11.5px]"
                placeholder="com.example.App"
                spellCheck={false}
                autoComplete="off"
                value={customBundle}
                disabled={busy}
                onChange={(event) => typeBundle(event.target.value)}
              />
            </label>
          )}

          {rawMode ? (
            <label className="flex flex-col gap-1 text-[11px] text-secondary">
              APNs Payload (JSON)
              <textarea
                className="mac-textarea thin-scroll"
                rows={6}
                spellCheck={false}
                value={rawJson}
                disabled={busy}
                onChange={(event) => setRawJson(event.target.value)}
              />
            </label>
          ) : (
            <>
              <label className="flex flex-col gap-1 text-[11px] text-secondary">
                Title
                <input
                  type="text"
                  className="mac-input"
                  placeholder="Title"
                  value={title}
                  disabled={busy}
                  onChange={(event) => setTitle(event.target.value)}
                />
              </label>
              <label className="flex flex-col gap-1 text-[11px] text-secondary">
                Body
                <input
                  type="text"
                  className="mac-input"
                  placeholder="Message body"
                  value={body}
                  disabled={busy}
                  onChange={(event) => setBody(event.target.value)}
                />
              </label>
              <div className="grid grid-cols-2 gap-1.5">
                <label className="flex flex-col gap-1 text-[11px] text-secondary">
                  Badge
                  <input
                    type="number"
                    className="mac-input tabular-nums"
                    min={0}
                    step={1}
                    placeholder="Optional"
                    value={badge}
                    disabled={busy}
                    onChange={(event) => setBadge(event.target.value)}
                  />
                </label>
                <label className="flex flex-col gap-1 text-[11px] text-secondary">
                  Sound
                  <input
                    type="text"
                    className="mac-input"
                    placeholder="default"
                    value={sound}
                    disabled={busy}
                    onChange={(event) => setSound(event.target.value)}
                  />
                </label>
              </div>
            </>
          )}

          <div className="flex gap-1.5 mt-0.5">
            <MacTooltip label="Open a .json or .apns payload file. You can also drop one on this card.">
              <button
                type="button"
                className="push-button small flex-none"
                disabled={busy}
                onClick={() => fileInput.current?.click()}
              >
                Open…
              </button>
            </MacTooltip>
            <input
              ref={fileInput}
              type="file"
              accept=".json,.apns"
              hidden
              aria-label="Payload file"
              onChange={(event) => {
                void openFile(event.target.files?.[0]);
                // So that choosing the same file again reads it again.
                event.target.value = '';
              }}
            />
            <button
              type="submit"
              className="push-button small primary flex-1"
              disabled={busy || (!bundleId && !rawMode)}
            >
              <Send className="w-3 h-3" strokeWidth={2} aria-hidden />
              Send Notification
            </button>
          </div>
        </form>

        {onNotifications && (
          <button type="button" className="push-button small" disabled={busy || !target}
            onClick={() => target && onNotifications(target)}>
            <Bell className="w-3 h-3" aria-hidden />
            Delivered Notifications…
          </button>
        )}

        {status && (
          <p className="text-[11px] text-secondary break-words" role="status">
            {status}
          </p>
        )}
        {error && (
          <p className="text-[11px] text-error break-words" role="alert">
            {error}
          </p>
        )}
      </div>
    </MacSection>
  );
}

function PermissionsCard({ isAndroid, isSimulator, apps, suggested, callTool, canChange, canList }: {
  isAndroid: boolean;
  isSimulator: boolean;
  apps: InstalledAppEntry[];
  suggested: string;
  callTool: CallTool;
  canChange: boolean;
  canList: boolean;
}) {
  const [chosenBundle, setSelectedBundle] = useState<string | null>(null);
  const selectedBundle = chosenBundle ?? suggested;
  const [customBundle, setCustomBundle] = useState('');
  const [service, setService] = useState(isAndroid ? 'location' : 'photos');
  const [busy, setBusy] = useState(false);
  const [status, setStatus] = useState('');
  const [error, setError] = useState('');

  /** What was said about the app chosen before does not hold for another. */
  function forget() {
    setStatus('');
    setError('');
  }
  function chooseApp(value: string) {
    setSelectedBundle(value);
    forget();
  }
  function typeBundle(value: string) {
    setCustomBundle(value);
    forget();
  }
  const [permissions, setPermissions] = useState<PermissionEntry[] | null>(null);

  const bundleId = selectedBundle === CUSTOM_BUNDLE
    ? customBundle.trim()
    : selectedBundle === ALL_APPS
      ? ''
      : selectedBundle;

  const serviceOptions = useMemo(
    () => (isAndroid
      ? PERMISSION_SERVICES.filter((opt) => opt.value !== 'reminders' && opt.value !== 'siri')
      : isSimulator ? [...PERMISSION_SERVICES, ...SIMULATOR_PERMISSION_SERVICES] : PERMISSION_SERVICES),
    [isAndroid, isSimulator],
  );

  const appGroups = useMemo(() => targetAppGroups(apps, [
    { value: ALL_APPS, label: 'All Apps (Reset Only)' },
    { value: CUSTOM_BUNDLE, label: isAndroid ? 'Custom Package Name…' : 'Custom Bundle ID…' },
  ]), [apps, isAndroid]);

  const fetchPermissions = useCallback(async () => (
    parsePermissions(await callTool('list_app_permissions'))
  ), [callTool]);

  const refreshPermissions = useCallback(async (isCurrent: () => boolean = () => true) => {
    setError('');
    setBusy(true);
    try {
      const entries = await fetchPermissions();
      if (isCurrent()) setPermissions(entries);
    } catch (failure) {
      if (isCurrent()) setError(errorMessage(failure));
    } finally {
      if (isCurrent()) setBusy(false);
    }
  }, [fetchPermissions]);

  useEffect(() => {
    let current = true;
    if (canList) void refreshPermissions(() => current);
    return () => { current = false; };
  }, [canList, refreshPermissions]);

  async function applyPermission(action: 'grant' | 'revoke' | 'reset', target = bundleId, selectedService = service) {
    setError('');
    setStatus('');
    const args: Record<string, unknown> = { action, service: selectedService };
    if (target) args.bundle_id = target;

    setBusy(true);
    setStatus('Updating permission…');
    try {
      const text = replyText(await callTool('set_app_permission', args), 'permission reply');
      setStatus(forPeople(text.trim()) || 'Permission updated.');
      if (canList) await refreshPermissions();
    } catch (failure) {
      setStatus('');
      setError(errorMessage(failure));
    } finally {
      setBusy(false);
    }
  }

  const visiblePermissions = permissions?.filter((entry) => !bundleId || entry.bundle_id === bundleId);
  return (
    <MacSection title="Permissions" titleId="permissions-heading">
      <div className="flex flex-col gap-2.5 p-2.5">
        <div className="flex flex-col gap-1">
          <span className="text-[11px] text-secondary">Target App</span>
          <MacSelect
            variant="boxed"
            ariaLabel="Target App"
            value={selectedBundle}
            groups={appGroups}
            placeholder="Choose an app…"
            disabled={busy}
            align="start"
            className="w-full"
            onValueChange={chooseApp}
          />
        </div>

        {selectedBundle === CUSTOM_BUNDLE && (
          <label className="flex flex-col gap-1 text-[11px] text-secondary">
            {isAndroid ? 'Package Name' : 'Bundle ID'}
            <input
              type="text"
              className="mac-input font-mono text-[11.5px]"
              placeholder={isAndroid ? 'com.example.app' : 'com.example.App'}
              spellCheck={false}
              autoComplete="off"
              value={customBundle}
              disabled={busy}
              onChange={(event) => typeBundle(event.target.value)}
            />
          </label>
        )}

        {canChange && (
          <>
            <div className="flex items-center justify-between gap-2 pt-0.5">
              <span className="inline-flex items-center gap-1.5 text-[12px] text-primary">
                <ShieldCheck className="w-3.5 h-3.5 text-secondary" strokeWidth={1.8} aria-hidden />
                Service
              </span>
              <MacSelect
                variant="inline"
                ariaLabel="Service"
                value={service}
                options={serviceOptions}
                disabled={busy}
                className="max-w-[62%]"
                onValueChange={setService}
              />
            </div>

            <div className="grid grid-cols-3 gap-1.5 pt-0.5">
              <button
                type="button"
                className="push-button small w-full"
                disabled={busy || !bundleId}
                onClick={() => void applyPermission('grant')}
              >
                Grant
              </button>
              <button
                type="button"
                className="push-button small w-full"
                disabled={busy || !bundleId}
                onClick={() => void applyPermission('revoke')}
              >
                Revoke
              </button>
              <button
                type="button"
                className="push-button small w-full"
                disabled={busy || (!bundleId && selectedBundle !== ALL_APPS)}
                onClick={() => void applyPermission('reset')}
              >
                Reset
              </button>
            </div>

            <p className="text-[10.5px] leading-snug text-tertiary">
              The device may quit the app when its permissions change.
            </p>
          </>
        )}

        {canList && (
          <div className="flex flex-col gap-2 border-t border-separator pt-2">
            <div className="flex items-center justify-between gap-2">
              <span className="text-[11px] text-secondary">Recorded Permissions</span>
              <button type="button" className="push-button small" disabled={busy}
                onClick={() => void refreshPermissions()}>Refresh</button>
            </div>
            {busy && !permissions && <p className="text-[11px] text-secondary" role="status">Reading permissions…</p>}
            {visiblePermissions?.length === 0 && <p className="text-[11px] text-secondary">No recorded permissions.</p>}
            {visiblePermissions?.map((entry) => (
              <div key={`${entry.bundle_id}:${entry.service}`} className="flex flex-col gap-1">
                <span className="text-[11px] break-words">
                  {serviceOptions.find((option) => option.value === entry.service)?.label ?? entry.service} · {entry.authorization}
                </span>
                {!bundleId && <span className="text-[10px] text-secondary break-all">{entry.bundle_id}</span>}
                {canChange && (
                  <div className="flex gap-1">
                    {(['grant', 'revoke', 'reset'] as const).map((action) => (
                      <button key={action} type="button" className="push-button small capitalize" disabled={busy}
                        onClick={() => void applyPermission(action, entry.bundle_id, entry.service)}>{action}</button>
                    ))}
                  </div>
                )}
              </div>
            ))}
          </div>
        )}

        {status && (
          <p className="text-[11px] text-secondary break-words" role="status">
            {status}
          </p>
        )}
        {error && (
          <p className="text-[11px] text-error break-words" role="alert">
            {error}
          </p>
        )}
      </div>
    </MacSection>
  );
}

function RelaunchCard({ isAndroid, apps, suggested, callTool }: CardApps & { isAndroid: boolean }) {
  const [chosenBundle, setSelectedBundle] = useState<string | null>(null);
  const selectedBundle = chosenBundle ?? suggested;
  const [customBundle, setCustomBundle] = useState('');
  const [localeChoice, setLocaleChoice] = useState('device');
  const [language, setLanguage] = useState('');
  const [locale, setLocale] = useState('');
  const [timeZone, setTimeZone] = useState('');
  const [busy, setBusy] = useState(false);
  const [status, setStatus] = useState('');
  const [error, setError] = useState('');

  /** What was said about the app chosen before does not hold for another. */
  function forget() {
    setStatus('');
    setError('');
  }
  function chooseApp(value: string) {
    setSelectedBundle(value);
    forget();
  }
  function typeBundle(value: string) {
    setCustomBundle(value);
    forget();
  }

  const bundleId = selectedBundle === CUSTOM_BUNDLE ? customBundle.trim() : selectedBundle;
  const appGroups = useMemo(() => targetAppGroups(apps, [
    { value: CUSTOM_BUNDLE, label: isAndroid ? 'Custom Package Name…' : 'Custom Bundle ID…' },
  ]), [apps, isAndroid]);

  const localeOptions = useMemo(
    () => RELAUNCH_LOCALES.map((entry) => ({ value: entry.value, label: entry.label })),
    [],
  );

  function handleLocaleSelect(value: string) {
    setLocaleChoice(value);
    const preset = RELAUNCH_LOCALES.find((entry) => entry.value === value);
    if (preset && value !== 'other') {
      setLanguage(preset.language);
      setLocale(preset.locale);
    }
  }

  async function handleRelaunch(event: React.FormEvent) {
    event.preventDefault();
    if (!bundleId) return;
    setError('');
    setStatus('Relaunching…');
    setBusy(true);
    try {
      const args: Record<string, unknown> = {
        bundle_id: bundleId,
        terminate_running: true,
      };
      if (language.trim()) args.language = language.trim();
      if (locale.trim()) args.locale = locale.trim();
      if (timeZone.trim()) args.time_zone = timeZone.trim();
      const text = replyText(await callTool('launch_app', args), 'relaunch reply');
      setStatus(forPeople(text.trim()) || 'App relaunched.');
    } catch (failure) {
      setStatus('');
      setError(errorMessage(failure));
    } finally {
      setBusy(false);
    }
  }

  return (
    <MacSection title="Relaunch with Overrides" titleId="relaunch-heading">
      <form className="flex flex-col gap-2.5 p-2.5" onSubmit={handleRelaunch}>
        <div className="flex flex-col gap-1">
          <span className="text-[11px] text-secondary">Target App</span>
          <MacSelect
            variant="boxed"
            ariaLabel="Target App for relaunch"
            value={selectedBundle}
            groups={appGroups}
            placeholder="Choose an app…"
            disabled={busy}
            align="start"
            className="w-full"
            onValueChange={chooseApp}
          />
        </div>

        {selectedBundle === CUSTOM_BUNDLE && (
          <label className="flex flex-col gap-1 text-[11px] text-secondary">
            {isAndroid ? 'Package Name' : 'Bundle ID'}
            <input
              type="text"
              className="mac-input font-mono text-[11.5px]"
              placeholder={isAndroid ? 'com.example.app' : 'com.example.App'}
              spellCheck={false}
              autoComplete="off"
              value={customBundle}
              disabled={busy}
              onChange={(event) => typeBundle(event.target.value)}
            />
          </label>
        )}

        <div className="flex items-center justify-between gap-2">
          <span className="inline-flex items-center gap-1.5 text-[12px] text-primary">
            <Globe className="w-3.5 h-3.5 text-secondary" strokeWidth={1.8} aria-hidden />
            Language
          </span>
          <MacSelect
            variant="inline"
            ariaLabel="Relaunch language"
            value={localeChoice}
            options={localeOptions}
            disabled={busy}
            className="max-w-[58%]"
            onValueChange={handleLocaleSelect}
          />
        </div>

        {localeChoice === 'other' && (
          <div className="grid grid-cols-2 gap-1.5">
            <label className="flex flex-col gap-1 text-[11px] text-secondary">
              Language Tag
              <input
                type="text"
                className="mac-input"
                placeholder="fr-CA"
                spellCheck={false}
                value={language}
                disabled={busy}
                onChange={(event) => setLanguage(event.target.value)}
              />
            </label>
            <label className="flex flex-col gap-1 text-[11px] text-secondary">
              Locale
              <input
                type="text"
                className="mac-input"
                placeholder="fr_CA"
                spellCheck={false}
                value={locale}
                disabled={busy}
                onChange={(event) => setLocale(event.target.value)}
              />
            </label>
          </div>
        )}

        {!isAndroid && (
          <div className="flex items-center justify-between gap-2">
            <span className="inline-flex items-center gap-1.5 text-[12px] text-primary">
              <Clock className="w-3.5 h-3.5 text-secondary" strokeWidth={1.8} aria-hidden />
              Time Zone
            </span>
            <MacSelect
              variant="inline"
              ariaLabel="Relaunch time zone"
              value={timeZone}
              options={RELAUNCH_TIME_ZONES}
              disabled={busy}
              className="max-w-[58%]"
              onValueChange={setTimeZone}
            />
          </div>
        )}

        <button
          type="submit"
          className="push-button small primary w-full"
          disabled={busy || !bundleId}
        >
          <RotateCw className="w-3 h-3" strokeWidth={2} aria-hidden />
          Relaunch App
        </button>

        <p className="text-[10.5px] leading-snug text-tertiary">
          Only this launch uses these overrides; the device keeps its own settings.
        </p>

        {status && (
          <p className="text-[11px] text-secondary break-words" role="status">
            {status}
          </p>
        )}
        {error && (
          <p className="text-[11px] text-error break-words" role="alert">
            {error}
          </p>
        )}
      </form>
    </MacSection>
  );
}
