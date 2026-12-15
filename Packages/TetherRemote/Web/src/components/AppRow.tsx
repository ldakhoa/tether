// One app in the Apps tab: its launch and quit buttons, and the menu with the rest, which a
// secondary click on the row opens too.

import { Ellipsis, Play, RotateCw, Square } from 'lucide-react';
import type { InstalledAppEntry } from '../lib/tools.ts';
import { MacContextMenu, MacMenu, MacMenuItem, MacMenuSeparator } from '../ui/MacMenu.tsx';
import { MacTooltip } from '../ui/MacTooltip.tsx';

export interface AppRowProps {
  app: InstalledAppEntry;
  badgeClass: string;
  isAndroid: boolean;
  canLaunch: boolean;
  canQuit: boolean;
  launching: boolean;
  quitting: boolean;
  onLaunch: () => void;
  onQuit: () => void;
  onCopyID: () => void;
  /** Left out when the app's preferences cannot be read. */
  onUserDefaults?: () => void;
  /** Left out when the app's files cannot be read. */
  onDataContainer?: () => void;
  /** Left out when the app cannot be uninstalled from here. */
  onUninstall?: () => void;
  uninstalling?: boolean;
  onNotifications?: () => void;
  onClearData?: () => void;
}

export function AppRow({
  app,
  badgeClass,
  isAndroid,
  canLaunch,
  canQuit,
  launching,
  quitting,
  onLaunch,
  onQuit,
  onCopyID,
  onUserDefaults,
  onDataContainer,
  onUninstall,
  uninstalling,
  onNotifications,
  onClearData,
}: AppRowProps) {
  const label = app.name || app.bundleId;
  const initial = label.trim().charAt(0).toUpperCase() || '?';
  const launchLabel = app.running ? 'Relaunch' : 'Launch';
  const menu = (
    <>
      <MacMenuItem label={isAndroid ? 'Copy Package Name' : 'Copy Bundle Identifier'} onClick={onCopyID} />
      {onUserDefaults && <MacMenuItem label="User Defaults…" onClick={onUserDefaults} />}
      {onDataContainer && <MacMenuItem label="App Data Container…" onClick={onDataContainer} />}
      {onNotifications && <MacMenuItem label="Delivered Notifications…" onClick={onNotifications} />}
      {onClearData && (
        <>
          <MacMenuSeparator />
          <MacMenuItem label="Clear App Data…" destructive disabled={launching || quitting} onClick={onClearData} />
        </>
      )}
      {onUninstall && (
        <>
          <MacMenuSeparator />
          <MacMenuItem label="Uninstall…" destructive disabled={uninstalling} onClick={onUninstall} />
        </>
      )}
    </>
  );

  return (
    <MacContextMenu
      trigger={(
        <li
          className="group flex items-center gap-2.5 min-h-[50px] px-2 py-1.5 rounded-[8px] hover:bg-hover transition-colors"
          data-bundle-id={app.bundleId}
        >
          <div
            className={`relative flex items-center justify-center flex-none w-7 h-7 rounded-[7px] text-[12px] font-bold shadow-xs select-none ${badgeClass}`}
            aria-hidden="true"
          >
            {initial}
            {app.running && (
              <span
                className="absolute -bottom-0.5 -right-0.5 w-2.5 h-2.5 rounded-full bg-success border-[1.5px] border-sidebar"
                title="Running"
              />
            )}
          </div>

          <div className="flex flex-1 flex-col gap-0.5 min-w-0">
            <div className="flex items-center gap-1.5 min-w-0">
              <span className="text-[12px] font-medium text-primary truncate leading-tight">{label}</span>
              {app.version && (
                <span className="text-[10.5px] text-tertiary tabular-nums flex-none">{app.version}</span>
              )}
            </div>
            <span className="font-mono text-[10.5px] text-secondary truncate leading-tight">{app.bundleId}</span>
          </div>

          <div className="flex flex-none items-center gap-1">
            {canLaunch && (
              <MacTooltip label={launchLabel}>
                <button
                  type="button"
                  className="push-button small w-[26px] h-[24px] px-0"
                  aria-label={`${launchLabel} ${label}`}
                  disabled={launching}
                  onClick={onLaunch}
                >
                  {app.running
                    ? <RotateCw className="w-3 h-3" strokeWidth={2} aria-hidden />
                    : <Play className="w-3 h-3 fill-current" strokeWidth={1.8} aria-hidden />}
                </button>
              </MacTooltip>
            )}
            {canQuit && app.running && (
              <MacTooltip label="Quit">
                <button
                  type="button"
                  className="push-button small w-[26px] h-[24px] px-0 text-error"
                  aria-label={`Quit ${label}`}
                  disabled={quitting}
                  onClick={onQuit}
                >
                  <Square className="w-2.5 h-2.5 fill-current" strokeWidth={1.8} aria-hidden />
                </button>
              </MacTooltip>
            )}
            <MacMenu
              trigger={(
                <button
                  type="button"
                  className="grid place-items-center w-[22px] h-[24px] p-0 rounded-[6px] border-0 bg-transparent text-secondary hover:text-primary hover:bg-hover data-[popup-open]:bg-hover"
                  aria-label={`More actions for ${label}`}
                >
                  <Ellipsis className="w-3.5 h-3.5" strokeWidth={2} aria-hidden />
                </button>
              )}
            >
              {menu}
            </MacMenu>
          </div>
        </li>
      )}
    >
      {menu}
    </MacContextMenu>
  );
}
