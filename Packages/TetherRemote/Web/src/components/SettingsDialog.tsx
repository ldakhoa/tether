// The Settings window, laid out like the Mac app's: a sidebar of panes and the chosen pane's
// settings in grouped cards. Two kinds of setting share the panes: the page's own, kept in this
// browser, and the host's (the Mac app or the standalone `tether serve`), read and changed through
// `get_tether_settings` and `set_tether_setting` when the host offers them to a paired browser.

import { Bot, Camera, Palette, Settings, Smartphone } from 'lucide-react';
import { useCallback, useEffect, useId, useLayoutEffect, useRef, useState } from 'react';
import type { KeyboardEvent, ReactNode } from 'react';
import { appearanceNote, onlyScheme, themeById } from '../lib/pageTheme.ts';
import type { ThemeMode } from '../lib/pageTheme.ts';
import type { StreamCodecPreference } from '../lib/streamCodec.ts';
import {
  GET_SETTINGS_TOOL,
  SET_SETTING_TOOL,
  choiceLabel,
  parseHostSettings,
  setSettingArguments,
  settingsInPane,
  withSetting,
} from '../lib/tetherSettings.ts';
import type { HostSetting } from '../lib/tetherSettings.ts';
import { notificationNote, type NotificationState } from '../lib/requestNotifications.ts';
import { replyText } from '../lib/tools.ts';
import type { RemoteResult } from '../types.ts';
import { MacSection, MacSegmentedControl } from '../ui/MacControls.tsx';
import { MacSelect } from '../ui/MacSelect.tsx';
import { GlassControls, type GlassControl } from '../ui/WindowGlass.tsx';
import { MacSwitch } from '../ui/MacSwitch.tsx';
import { ThemeGrid } from './ThemeGrid.tsx';
import { JevSettings, type JevProps } from './JevSettings.tsx';
import { RunGoalSettings, type RunGoalProps } from './RunGoalSettings.tsx';

/** The panes, named and ordered as in the Mac app's Settings. `local` ones hold the page's own
 * settings and always show; the others show when the host has a setting in them. */
const PANES = [
  { id: 'General', icon: Settings, local: true },
  { id: 'Appearance', icon: Palette, local: true },
  { id: 'Simulators', icon: Smartphone, local: false },
  { id: 'Capture', icon: Camera, local: true },
  { id: 'Agents', icon: Bot, local: false },
] as const;

type PaneId = typeof PANES[number]['id'];

/** The heading over the page's own settings, beside the host's under its name. */
const THIS_BROWSER = 'This Browser';

const THEME_OPTIONS: readonly { value: ThemeMode; label: string }[] = [
  { value: 'system', label: 'System' },
  { value: 'light', label: 'Light' },
  { value: 'dark', label: 'Dark' },
];

const CODEC_OPTIONS: readonly { value: StreamCodecPreference; label: string }[] = [
  { value: 'auto', label: 'Auto' },
  { value: 'h264', label: 'H.264' },
  { value: 'mjpeg', label: 'MJPEG' },
];

interface SettingsDialogProps {
  /** The switch for notifications of what devices need, when the host tells the page of it. */
  notifications: { state: NotificationState; setOn: (on: boolean) => void } | null;
  jev: JevProps | null;
  /** The run_goal switch, when the host gives this browser one (`tether serve`). */
  runGoal: RunGoalProps | null;
  open: boolean;
  onClose: () => void;
  showsFrame: boolean;
  onShowsFrameChange: (shows: boolean) => void;
  showTouches: boolean;
  onShowTouchesChange: (shows: boolean) => void;
  streamCodec: StreamCodecPreference;
  onStreamCodecChange: (preference: StreamCodecPreference) => void;
  glass: GlassControl;
  themeMode: ThemeMode;
  onThemeModeChange: (mode: ThemeMode) => void;
  /** The chosen colour theme (`pageTheme.ts`). */
  themeId: string;
  onThemeIdChange: (id: string) => void;
  screenshotFrame: boolean;
  onScreenshotFrameChange: (included: boolean) => void;
  /** The host's name, heading its settings. */
  hostName: string;
  /** Calls a tool on the host, or nothing when it does not offer its settings to this browser. */
  callHostTool: ((tool: string, args: Record<string, unknown>) => Promise<RemoteResult>) | null;
}

/** One setting: its title and the line under it on the left, its control on the right. */
function SettingRow({ title, detail, children }: { title: string; detail: string; children: ReactNode }) {
  return (
    <div className="flex items-center justify-between gap-4 py-2.5">
      <div className="min-w-0">
        <div className="text-[12.5px] text-primary">{title}</div>
        <div className="mt-0.5 text-[11.5px] leading-snug text-secondary">{detail}</div>
      </div>
      <div className="flex-none">{children}</div>
    </div>
  );
}

function SettingCard({ title, children }: { title: string; children: ReactNode }) {
  return (
    <MacSection title={title}>
      <div className="px-3 divide-y divide-separator">{children}</div>
    </MacSection>
  );
}

export function SettingsDialog({
  notifications,
  jev,
  runGoal,
  open,
  onClose,
  showsFrame,
  onShowsFrameChange,
  showTouches,
  onShowTouchesChange,
  streamCodec,
  onStreamCodecChange,
  glass,
  themeMode,
  onThemeModeChange,
  themeId,
  onThemeIdChange,
  screenshotFrame,
  onScreenshotFrameChange,
  hostName,
  callHostTool,
}: SettingsDialogProps) {
  const dialogRef = useRef<HTMLDialogElement>(null);
  const tabsRef = useRef<HTMLDivElement>(null);
  const [pane, setPane] = useState<PaneId>('General');
  const [hostSettings, setHostSettings] = useState<readonly HostSetting[]>([]);
  const [hostProblem, setHostProblem] = useState<string | null>(null);
  const baseId = useId();
  const tabId = (id: PaneId) => `${baseId}-tab-${id}`;
  const panelId = `${baseId}-panel`;
  const glassSwitch = useRef<HTMLElement | null>(null);
  const restoreGlassFocus = useRef(false);

  // Changing material swaps the switch implementation. Keep keyboard focus on it.
  useLayoutEffect(() => {
    if (!restoreGlassFocus.current) return;
    restoreGlassFocus.current = false;
    glassSwitch.current?.focus({ preventScroll: true });
  }, [glass.enabled]);

  useEffect(() => {
    const dialog = dialogRef.current;
    if (!dialog) return;
    if (open) {
      if (!dialog.open) dialog.showModal();
    } else if (dialog.open) {
      dialog.close();
    }
  }, [open]);

  // The host's settings are read each time the window opens: an agent or the Mac may have
  // changed one since.
  const readHostSettings = useCallback(async () => {
    if (!callHostTool) {
      setHostSettings([]);
      setHostProblem(null);
      return;
    }
    try {
      setHostSettings(parseHostSettings(await callHostTool(GET_SETTINGS_TOOL, {})));
      setHostProblem(null);
    } catch (error) {
      setHostProblem(error instanceof Error ? error.message : String(error));
    }
  }, [callHostTool]);

  useEffect(() => {
    if (open) void readHostSettings();
  }, [open, readHostSettings]);

  // A change shows at once; when the host refuses it, its reason shows and the list is read again.
  async function changeHostSetting(setting: HostSetting, value: boolean | string) {
    if (!callHostTool || value === setting.value) return;
    setHostSettings((current) => withSetting(current, setting.key, value));
    setHostProblem(null);
    try {
      replyText(await callHostTool(SET_SETTING_TOOL, setSettingArguments(setting.key, value)), 'answer');
    } catch (error) {
      await readHostSettings();
      setHostProblem(error instanceof Error ? error.message : String(error));
    }
  }

  const selectedTheme = themeById(themeId);
  const panes = PANES.filter((item) => item.local || (item.id === 'Agents' && (jev || runGoal)) || settingsInPane(hostSettings, item.id).length > 0);
  const shownPane = panes.some((item) => item.id === pane) ? pane : 'General';
  const hostRows = settingsInPane(hostSettings, shownPane);

  // The panes are a tab list: the arrow keys move between them, as in a sidebar.
  function handleTabKey(event: KeyboardEvent<HTMLDivElement>) {
    const index = panes.findIndex((item) => item.id === shownPane);
    let next = index;
    if (event.key === 'ArrowDown' || event.key === 'ArrowRight') next = (index + 1) % panes.length;
    else if (event.key === 'ArrowUp' || event.key === 'ArrowLeft') next = (index + panes.length - 1) % panes.length;
    else if (event.key === 'Home') next = 0;
    else if (event.key === 'End') next = panes.length - 1;
    else return;
    event.preventDefault();
    const target = panes[next];
    if (!target) return;
    setPane(target.id);
    tabsRef.current?.querySelector<HTMLElement>(`[id="${tabId(target.id)}"]`)?.focus();
  }

  return (
    <dialog
      ref={dialogRef}
      id="settings-dialog"
      className="dialog settings-dialog"
      aria-label="Settings"
      onClose={onClose}
    >
      <div className="settings-layout">
        <div
          ref={tabsRef}
          className="settings-sidebar"
          role="tablist"
          aria-label="Settings"
          aria-orientation="vertical"
          onKeyDown={handleTabKey}
        >
          {panes.map((item) => {
            const selected = item.id === shownPane;
            const PaneIcon = item.icon;
            return (
              <button
                key={item.id}
                id={tabId(item.id)}
                type="button"
                role="tab"
                className="settings-tab"
                aria-selected={selected}
                aria-controls={panelId}
                tabIndex={selected ? 0 : -1}
                onClick={() => setPane(item.id)}
              >
                <PaneIcon className="w-3.5 h-3.5 flex-none" strokeWidth={1.8} aria-hidden />
                <span className="truncate">{item.id}</span>
              </button>
            );
          })}
        </div>

        <div className="flex flex-col min-w-0 flex-1">
          <div
            key={shownPane}
            id={panelId}
            role="tabpanel"
            aria-labelledby={tabId(shownPane)}
            className="settings-pane"
          >
            <h2 className="text-[15px] font-semibold text-primary">{shownPane}</h2>

            {open && shownPane === 'General' && (
              <GlassControls className="contents">
                <SettingCard title={THIS_BROWSER}>
                  <SettingRow title="Show Device Frame" detail="Draws the device around its screen.">
                    <MacSwitch
                      checked={showsFrame}
                      ariaLabel="Show Device Frame"
                      onCheckedChange={onShowsFrameChange}
                    />
                  </SettingRow>
                  <SettingRow
                    title="Show Touches"
                    detail="Shows a dot where your clicks and gestures touch the screen."
                  >
                    <MacSwitch
                      checked={showTouches}
                      ariaLabel="Show Touches"
                      onCheckedChange={onShowTouchesChange}
                    />
                  </SettingRow>
                  {notifications && (
                    <SettingRow title="Notifications" detail={notificationNote(notifications.state)}>
                      <MacSwitch
                        checked={notifications.state === 'on'}
                        disabled={notifications.state === 'unsupported' || notifications.state === 'denied'}
                        ariaLabel="Notifications"
                        onCheckedChange={notifications.setOn}
                      />
                    </SettingRow>
                  )}
                  <SettingRow
                    title="Stream Codec"
                    detail="Auto tries H.264 with the browser’s decoder, then software decoding, then MJPEG."
                  >
                    <div className="w-[190px]">
                      <MacSegmentedControl
                        value={streamCodec}
                        options={CODEC_OPTIONS}
                        ariaLabel="Stream Codec"
                        onChange={onStreamCodecChange}
                      />
                    </div>
                  </SettingRow>
                </SettingCard>
              </GlassControls>
            )}

            {open && shownPane === 'Appearance' && (
              <div className="appearance-pane">
                <GlassControls className="contents">
                  <div className="appearance-section">
                    <div className="appearance-choice">
                      <MacSegmentedControl
                        value={themeMode}
                        options={THEME_OPTIONS}
                        ariaLabel="Appearance"
                        disabled={onlyScheme(selectedTheme) !== null && !selectedTheme.isDefault}
                        onChange={onThemeModeChange}
                      />
                    </div>
                    <p className="settings-caption">{appearanceNote(selectedTheme)}</p>
                  </div>
                  <div className="mac-card px-3">
                    <SettingRow title="Liquid Glass" detail={glass.detail}>
                      <MacSwitch
                        ref={control => { glassSwitch.current = control; }}
                        checked={glass.enabled}
                        disabled={glass.disabled}
                        ariaLabel="Liquid Glass"
                        onCheckedChange={next => {
                          restoreGlassFocus.current = document.activeElement === glassSwitch.current;
                          glass.onChange(next);
                        }}
                      />
                    </SettingRow>
                  </div>
                </GlassControls>
                <ThemeGrid themeId={themeId} themeMode={themeMode} onChange={onThemeIdChange} />
              </div>
            )}

            {open && shownPane === 'Capture' && (
              <GlassControls className="contents">
                <SettingCard title={THIS_BROWSER}>
                  <SettingRow
                    title="Draw the Device Around Screenshots"
                    detail="Screenshots include the phone or tablet around the screen, for devices Tether has a frame for."
                  >
                    <MacSwitch
                      checked={screenshotFrame}
                      ariaLabel="Draw the Device Around Screenshots"
                      onCheckedChange={onScreenshotFrameChange}
                    />
                  </SettingRow>
                </SettingCard>
              </GlassControls>
            )}

            {open && shownPane === 'Agents' && runGoal && (
              <SettingCard title="Goals">
                <RunGoalSettings {...runGoal} />
              </SettingCard>
            )}
            {open && shownPane === 'Agents' && jev && (
              <SettingCard title="Jev">
                <JevSettings {...jev} />
              </SettingCard>
            )}
            {open && hostRows.length > 0 && (
              <SettingCard title={hostName}>
                {hostRows.map((setting) => (
                  <SettingRow key={setting.key} title={setting.title} detail={setting.line}>
                    {typeof setting.value === 'boolean' ? (
                      <MacSwitch
                        checked={setting.value}
                        ariaLabel={setting.title}
                        onCheckedChange={(next) => void changeHostSetting(setting, next)}
                      />
                    ) : (setting.choices?.length ?? 0) <= 3 ? (
                      <div className="w-[190px]">
                        <MacSegmentedControl
                          value={setting.value}
                          options={(setting.choices ?? []).map((word) => ({ value: word, label: choiceLabel(word) }))}
                          ariaLabel={setting.title}
                          onChange={(next) => void changeHostSetting(setting, next)}
                        />
                      </div>
                    ) : (
                      <MacSelect
                        value={setting.value}
                        options={(setting.choices ?? []).map((word) => ({ value: word, label: choiceLabel(word) }))}
                        ariaLabel={setting.title}
                        container={dialogRef}
                        onValueChange={(next) => void changeHostSetting(setting, next)}
                      />
                    )}
                  </SettingRow>
                ))}
              </SettingCard>
            )}
          </div>

          <div className="flex items-center justify-between gap-3 pt-3">
            <span className="text-[11.5px] text-error min-w-0" role="status">{hostProblem ?? ''}</span>
            <button
              type="button"
              className="push-button primary flex-none"
              onClick={() => dialogRef.current?.close()}
            >
              Done
            </button>
          </div>
        </div>
      </div>
    </dialog>
  );
}
