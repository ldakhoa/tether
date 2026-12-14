// The title bar above the mirror canvas, matching the Mac app's CanvasToolbar: sidebar toggle,
// device name/system, Capture Keyboard, Zoom (Out / Fit / 1:1 / In), Take Offline, Design Tools,
// Device Frame (where the bar is narrow, Zoom and Take Offline are in More Actions),
// More Actions (Type Text, Hide Keyboard, Copy Screen, Inspect Views, Show Touches, the System items,
// Lock, Volume, Mute, Siri or Assistant, Import Media, Reconnect, Start/Shut Down, Settings), and
// the Right Inspector toggle.

import {
  Bell,
  ChevronLeft,
  Check,
  Copy,
  Fingerprint,
  ImagePlus,
  Keyboard,
  KeyboardOff,
  Layers3,
  LayoutFreeform,
  LayoutGrid,
  ListChecks,
  Lock,
  Mic,
  Play,
  Power,
  RefreshCw,
  Search,
  Settings,
  SlidersHorizontal,
  Vibrate,
  PackagePlus,
  Volume1,
  Volume2,
  VolumeX,
  Eraser,
  RotateCcw,
} from 'lucide-react';
import { useLayoutEffect, useRef, useState } from 'react';
import type { Ref, RefObject } from 'react';
import { SHORTCUTS } from '../lib/shortcuts.ts';
import { assistantButton, muteMenuItem } from '../lib/deviceActions.ts';
import { supportsButton } from '../lib/frameButtons.ts';
import type { SystemActionName, SystemMenuItem } from '../lib/deviceActions.ts';
import type { OfflineControl } from '../lib/offline.ts';
import { describeSystem } from '../lib/devices.ts';
import { titleBarIsCompact } from '../lib/titleBar.ts';
import type {
  DesignToolsState,
  Device,
  DeviceCapabilities,
  HardwareButton,
  MirrorStatus,
} from '../types.ts';
import {
  MacContextMenu,
  MacMenu,
  MacMenuCheckboxItem,
  MacMenuItem,
  MacMenuNote,
  MacMenuSeparator,
} from '../ui/MacMenu.tsx';
import { MacTooltip } from '../ui/MacTooltip.tsx';
import { DesignToolsPopover } from './DesignToolsPopover.tsx';
import { OfflineButton } from './OfflineToggle.tsx';
import { Icon } from './Icon.tsx';

/** Whether the bar is too narrow for all of its controls, as its own width changes. */
function useCompactBar(bar: RefObject<HTMLElement | null>): boolean {
  const [compact, setCompact] = useState(false);
  useLayoutEffect(() => {
    const element = bar.current;
    if (!element) return undefined;
    const measure = () => setCompact(titleBarIsCompact(element.getBoundingClientRect().width));
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(element);
    return () => observer.disconnect();
  }, [bar]);
  return compact;
}

const SYSTEM_ICONS: Record<SystemActionName, typeof Bell> = {
  control_center: SlidersHorizontal,
  notification_center: Bell,
  spotlight: Search,
};

export interface ZoomControlsState {
  mode: 'fit' | number;
  canZoomIn: boolean;
  canZoomOut: boolean;
}

/** The two ways the page shows several devices at once. */
export type DevicesLayout = 'canvas' | 'grid';

interface TitlebarProps {
  /**
   * Why this person may not act on the device shown (`heldReason`): someone else holds it. What
   * acts on it is switched off with this reason; what only looks stays.
   */
  held?: string | null;
  gridActive: boolean;
  /** The canvas: several devices side by side. Exclusive with the Grid. */
  canvasActive: boolean;
  /** How several devices are shown when the one button for it is clicked: the canvas, unless the Grid was chosen. */
  devicesLayout: DevicesLayout;
  /** Shows one device, or several on the canvas or in the Grid. */
  onChooseView: (view: 'single' | DevicesLayout) => void;
  /** "4 devices · Apple Watch Ultra 4" while the canvas shows. */
  canvasSubtitle: string;
  device: Device | null;
  activeDisplayLabel?: 'Cover' | 'Inner' | null;
  mirrorStatus: MirrorStatus;
  capabilities: DeviceCapabilities | undefined;
  sidebarShown: boolean;
  compact: boolean;
  onShowSidebar: () => void;
  showSidebarButtonRef: Ref<HTMLButtonElement>;
  capturesKeyboard: boolean;
  onToggleCaptureKeyboard: () => void;
  zoom: ZoomControlsState;
  onZoomOut: () => void;
  onZoomFit: () => void;
  onZoomActual: () => void;
  onZoomIn: () => void;
  designTools: DesignToolsState;
  onChangeDesignTools: (patch: Partial<DesignToolsState>) => void;
  onPickComparison: (file: File) => void;
  onClearComparison: () => void;
  showsFrame: boolean;
  onToggleFrame: () => void;
  showTouches: boolean;
  onCaptureFlow?: () => void;
  onToggleShowTouches: (checked: boolean) => void;
  /** Left out while the live device takes no photos or videos. */
  onImportMedia?: () => void;
  onAddApps?: () => void;
  onOpenTypeText: () => void;
  canGoBack: boolean;
  onGoBack: () => void;
  canHideKeyboard: boolean;
  /** The selected device is an iPhone or iPad simulator whose keyboard the host can toggle. */
  canToggleKeyboard: boolean;
  onToggleKeyboard: () => void;
  onHideKeyboard: () => void;
  canShake: boolean;
  onShake: () => void;
  canTouchFingerprint: boolean;
  onTouchFingerprint: () => void;
  /** Control Center, Notification Center and Spotlight, as the device has them. */
  systemItems: SystemMenuItem[];
  onSystemAction: (action: SystemActionName) => void;
  canMute: boolean;
  muted: boolean;
  /** Mute or Unmute is still stepping the volume. */
  muting: boolean;
  onToggleMute: () => void;
  onCopyScreen: () => void;
  canInspectViews: boolean;
  onInspectViews: () => void;
  onPressButton: (button: HardwareButton) => void;
  onReconnect: () => void;
  canShutdown: boolean;
  onBoot: (device: Device) => void;
  /** Ask to restart the selected device; absent where it cannot be. */
  onRestart?: () => void;
  /** Ask to erase the selected device; absent where it cannot be. */
  onErase?: () => void;
  /** Take Offline or Bring Online for the selected device; null when there is no such button. */
  offline: OfflineControl | null;
  onToggleOffline: () => void;
  onShutdown: (device: Device) => void;
  inspectorAvailable: boolean;
  inspectorShown: boolean;
  onToggleInspector: () => void;
  onOpenSettings: () => void;
}

export function Titlebar({
  held = null,
  gridActive,
  canvasActive,
  devicesLayout,
  onChooseView,
  canvasSubtitle,
  device,
  activeDisplayLabel = null,
  mirrorStatus,
  capabilities,
  sidebarShown,
  compact,
  onShowSidebar,
  showSidebarButtonRef,
  capturesKeyboard,
  onToggleCaptureKeyboard,
  zoom,
  onZoomOut,
  onZoomFit,
  onZoomActual,
  onZoomIn,
  designTools,
  onChangeDesignTools,
  onPickComparison,
  onClearComparison,
  showsFrame,
  onToggleFrame,
  showTouches,
  onCaptureFlow,
  onToggleShowTouches,
  onImportMedia,
  onAddApps,
  onOpenTypeText,
  canGoBack,
  onGoBack,
  canHideKeyboard,
  canToggleKeyboard,
  onToggleKeyboard,
  onHideKeyboard,
  canShake,
  onShake,
  canTouchFingerprint,
  onTouchFingerprint,
  systemItems,
  onSystemAction,
  canMute,
  muted,
  muting,
  onToggleMute,
  onCopyScreen,
  canInspectViews,
  onInspectViews,
  onPressButton,
  onReconnect,
  canShutdown,
  onBoot,
  onRestart,
  onErase,
  offline,
  onToggleOffline,
  onShutdown,
  inspectorAvailable,
  inspectorShown,
  onToggleInspector,
  onOpenSettings,
}: TitlebarProps) {
  const isAndroid = device?.platform === 'android';
  const hasPicture = mirrorStatus === 'live';
  // The canvas zooms its whole surface, whether or not the selected device shows a picture.
  const canZoom = canvasActive || hasPicture;
  const inspectorLabel = inspectorShown ? 'Hide Inspector' : 'Show Inspector';
  const frameLabel = showsFrame ? 'Hide Device Frame' : 'Show Device Frame';
  const keyboardLabel = capturesKeyboard ? 'Release Keyboard' : 'Capture Keyboard';
  // One button shows several devices or goes back to one; its menu chooses between the canvas and the Grid.
  const devicesShown = gridActive || canvasActive;
  const shownLayout: DevicesLayout = gridActive ? 'grid' : canvasActive ? 'canvas' : devicesLayout;
  const DevicesIcon = shownLayout === 'grid' ? LayoutGrid : LayoutFreeform;
  const devicesLabel = devicesShown
    ? 'Show One Device'
    : shownLayout === 'grid' ? 'Show Devices in a Grid' : 'Show Devices on a Canvas';
  const chosen = (view: 'single' | DevicesLayout) => (
    (view === 'single' ? !devicesShown : devicesShown && shownLayout === view)
      ? <Check className="w-3.5 h-3.5" strokeWidth={2} aria-hidden />
      : <span className="inline-block w-3.5" aria-hidden />
  );
  const bar = useRef<HTMLElement>(null);
  const narrow = useCompactBar(bar);
  const subtitle = canvasActive ? canvasSubtitle : device
    ? [describeSystem(device), activeDisplayLabel].filter(Boolean).join(' · ')
    : '';

  return (
    <header ref={bar} className="relative z-10 flex flex-none items-center gap-3 h-[52px] px-4">
      <MacTooltip label="Show Sidebar" shortcut={SHORTCUTS.sidebar.symbols}>
        <button
          ref={showSidebarButtonRef}
          id="sidebar-show"
          type="button"
          className="glass-button -ml-1"
          aria-label="Show Sidebar"
          aria-controls="sidebar"
          aria-expanded={sidebarShown}
          hidden={sidebarShown && !compact}
          onClick={onShowSidebar}
        >
          <Icon name="sidebar" />
        </button>
      </MacTooltip>

      <div className="min-w-0 flex flex-col justify-center">
        <h2
          id="device-title"
          className="text-[13px] font-semibold leading-tight text-primary truncate"
        >
          {gridActive ? 'Devices' : canvasActive ? 'Canvas' : device?.name ?? 'Tether'}
        </h2>
        <p
          id="device-subtitle"
          className="text-[11px] leading-tight text-secondary truncate mt-0.5"
        >
          {subtitle}
        </p>
      </div>

      <div className="flex flex-none items-center gap-2 ml-auto">
        <MacContextMenu
          trigger={(
            <span className="contents">
              <MacTooltip label={`${devicesLabel} (right-click for the layout)`}>
                <button
                  type="button"
                  className="glass-button"
                  aria-label="Several Devices"
                  aria-pressed={devicesShown}
                  onClick={() => onChooseView(devicesShown ? 'single' : devicesLayout)}
                >
                  <DevicesIcon size={16} strokeWidth={1.8} aria-hidden="true" />
                </button>
              </MacTooltip>
            </span>
          )}
        >
          <MacMenuItem icon={chosen('single')} label="One Device" onClick={() => onChooseView('single')} />
          <MacMenuSeparator />
          <MacMenuItem icon={chosen('canvas')} label="Canvas" onClick={() => onChooseView('canvas')} />
          <MacMenuItem icon={chosen('grid')} label="Grid" onClick={() => onChooseView('grid')} />
        </MacContextMenu>
        <MacTooltip label={keyboardLabel}>
          <button
            id="button-capture-keyboard"
            type="button"
            className={`glass-button ${capturesKeyboard ? 'bg-accent! text-on-accent! border-accent!' : ''}`}
            aria-label={keyboardLabel}
            aria-pressed={capturesKeyboard}
            hidden={gridActive}
            disabled={!capabilities?.keyboard || !hasPicture || Boolean(held)}
            title={held ?? undefined}
            onClick={onToggleCaptureKeyboard}
          >
            <Icon name="keyboard" className="icon w-4 h-4" />
          </button>
        </MacTooltip>

        <div className="capsule titlebar-capsule" role="group" aria-label="Zoom" hidden={gridActive || narrow}>
          <MacTooltip label="Zoom Out" shortcut="⌘−">
            <button
              id="button-zoom-out"
              type="button"
              className="capsule-button"
              aria-label="Zoom Out"
              disabled={!canZoom || !zoom.canZoomOut}
              onClick={onZoomOut}
            >
              <Icon name="zoom-out" className="icon w-4 h-4" />
            </button>
          </MacTooltip>
          <MacTooltip label="Zoom to Fit" shortcut="⌘0">
            <button
              id="button-zoom-fit"
              type="button"
              className="capsule-button"
              aria-label="Zoom to Fit"
              aria-pressed={zoom.mode === 'fit'}
              disabled={!canZoom}
              onClick={onZoomFit}
            >
              <Icon name="zoom-fit" className="icon w-4 h-4" />
            </button>
          </MacTooltip>
          <MacTooltip label="Actual Size" shortcut="⌘1">
            <button
              id="button-zoom-actual"
              type="button"
              className="capsule-button"
              aria-label="Actual Size"
              aria-pressed={zoom.mode === 1}
              disabled={!canZoom}
              onClick={onZoomActual}
            >
              <Icon name="zoom-actual" className="icon w-4 h-4" />
            </button>
          </MacTooltip>
          <MacTooltip label="Zoom In" shortcut="⌘+">
            <button
              id="button-zoom-in"
              type="button"
              className="capsule-button"
              aria-label="Zoom In"
              disabled={!canZoom || !zoom.canZoomIn}
              onClick={onZoomIn}
            >
              <Icon name="zoom-in" className="icon w-4 h-4" />
            </button>
          </MacTooltip>
        </div>

        <div className="capsule titlebar-capsule">
          {offline && !narrow && !gridActive && !canvasActive && (
            <OfflineButton control={offline} onClick={onToggleOffline} />
          )}

          {!gridActive && (
            <DesignToolsPopover
              disabled={!hasPicture || canvasActive}
              help={canvasActive ? 'Design Tools: open the device alone to use them' : undefined}
              state={designTools}
              onChange={onChangeDesignTools}
              onPickComparison={onPickComparison}
              onClearComparison={onClearComparison}
            />
          )}

          <MacTooltip label={frameLabel}>
            <button
              id="button-frame-toggle"
              type="button"
              className="capsule-button"
              aria-label={frameLabel}
              aria-pressed={showsFrame}
              hidden={gridActive}
              disabled={!device}
              onClick={onToggleFrame}
            >
              <Icon name={isAndroid ? 'android-frame' : 'device-frame'} className="icon w-4 h-4" />
            </button>
          </MacTooltip>

          <MacMenu
            trigger={(
              <button
                id="button-more-actions"
                type="button"
                className="capsule-button"
                aria-label="More Actions"
                title="More Actions"
              >
                <Icon name="ellipsis" className="icon w-4 h-4" />
              </button>
            )}
          >
            {held && device && <MacMenuNote>{held}</MacMenuNote>}
            {narrow && !gridActive && (
              <>
                <MacMenuItem
                  label="Zoom In"
                  shortcut="⌘+"
                  disabled={!canZoom || !zoom.canZoomIn}
                  onClick={onZoomIn}
                />
                <MacMenuItem
                  label="Zoom Out"
                  shortcut="⌘−"
                  disabled={!canZoom || !zoom.canZoomOut}
                  onClick={onZoomOut}
                />
                <MacMenuItem label="Zoom to Fit" shortcut="⌘0" disabled={!canZoom} onClick={onZoomFit} />
                <MacMenuItem label="Actual Size" shortcut="⌘1" disabled={!canZoom} onClick={onZoomActual} />
                <MacMenuSeparator />
              </>
            )}
            {device && (
              <>
                {offline && narrow && !canvasActive && (
                  <MacMenuItem
                    icon={<Icon name="airplane" className="icon w-3.5 h-3.5" />}
                    label={offline.label}
                    // Never disabled: choosing it says why it cannot be done.
                    onClick={onToggleOffline}
                  />
                )}
                <MacMenuItem
                  icon={<Keyboard className="w-3.5 h-3.5" strokeWidth={1.8} aria-hidden />}
                  label="Type Text…"
                  disabled={!capabilities?.keyboard || !hasPicture || Boolean(held)}
                  reason={held ?? undefined}
                  onClick={onOpenTypeText}
                />
                {canToggleKeyboard && (
                  <MacMenuItem
                    icon={<Keyboard className="w-3.5 h-3.5" strokeWidth={1.8} aria-hidden />}
                    label="Toggle Software Keyboard"
                    shortcut={SHORTCUTS.keyboard.symbols}
                    disabled={device.state !== 'booted' || Boolean(held)}
                    reason={held ?? undefined}
                    onClick={onToggleKeyboard}
                  />
                )}
                {canHideKeyboard && (
                  <MacMenuItem
                    icon={<KeyboardOff className="w-3.5 h-3.5" strokeWidth={1.8} aria-hidden />}
                    label="Hide Keyboard"
                    disabled={device.state !== 'booted' || Boolean(held)}
                    reason={held ?? undefined}
                    onClick={onHideKeyboard}
                  />
                )}
                <MacMenuItem
                  icon={<Copy className="w-3.5 h-3.5" strokeWidth={1.8} aria-hidden />}
                  label="Copy Screen"
                  disabled={device.state !== 'booted'}
                  onClick={onCopyScreen}
                />
                {canInspectViews && (
                  <MacMenuItem
                    icon={<Layers3 className="w-3.5 h-3.5" strokeWidth={1.8} aria-hidden />}
                    label="Inspect Views…"
                    disabled={device.state !== 'booted' || Boolean(held)}
                    reason={held ?? undefined}
                    onClick={onInspectViews}
                  />
                )}
                <MacMenuCheckboxItem
                  label="Show Touches"
                  checked={showTouches}
                  onCheckedChange={onToggleShowTouches}
                />
                {onCaptureFlow && <MacMenuItem
                  icon={<ListChecks className="w-3.5 h-3.5" strokeWidth={1.8} aria-hidden />}
                  label="Capture Flow…"
                  onClick={onCaptureFlow}
                />}
                <MacMenuSeparator />
                {isAndroid && canGoBack && (
                  <MacMenuItem
                    icon={<ChevronLeft className="w-3.5 h-3.5" strokeWidth={1.8} aria-hidden />}
                    label="Back"
                    disabled={device.state !== 'booted' || Boolean(held)}
                    reason={held ?? undefined}
                    onClick={onGoBack}
                  />
                )}
                <MacMenuItem
                  icon={<LayoutGrid className="w-3.5 h-3.5" strokeWidth={1.8} aria-hidden />}
                  label={isAndroid ? 'Recents' : 'App Switcher'}
                  disabled={!capabilities?.buttons || Boolean(held)}
                  reason={held ?? undefined}
                  onClick={() => onPressButton('appSwitcher')}
                />
                {systemItems.map((item) => {
                  const SystemIcon = SYSTEM_ICONS[item.action];
                  return (
                    <MacMenuItem
                      key={item.action}
                      icon={<SystemIcon className="w-3.5 h-3.5" strokeWidth={1.8} aria-hidden />}
                      label={item.label}
                      disabled={device.state !== 'booted' || Boolean(held)}
                      reason={held ?? undefined}
                      onClick={() => onSystemAction(item.action)}
                    />
                  );
                })}
                {supportsButton(device, 'lock') && (
                  <MacMenuItem
                    icon={isAndroid
                      ? <Power className="w-3.5 h-3.5" strokeWidth={1.8} aria-hidden />
                      : <Lock className="w-3.5 h-3.5" strokeWidth={1.8} aria-hidden />}
                    label={isAndroid ? 'Power' : 'Lock'}
                    disabled={!capabilities?.buttons || Boolean(held)}
                    reason={held ?? undefined}
                    onClick={() => onPressButton('lock')}
                  />
                )}
                {supportsButton(device, 'volumeUp') && (
                  <>
                    <MacMenuItem
                      icon={<Volume2 className="w-3.5 h-3.5" strokeWidth={1.8} aria-hidden />}
                      label="Volume Up"
                      disabled={!capabilities?.buttons || Boolean(held)}
                      reason={held ?? undefined}
                      onClick={() => onPressButton('volumeUp')}
                    />
                    <MacMenuItem
                      icon={<Volume1 className="w-3.5 h-3.5" strokeWidth={1.8} aria-hidden />}
                      label="Volume Down"
                      disabled={!capabilities?.buttons || Boolean(held)}
                      reason={held ?? undefined}
                      onClick={() => onPressButton('volumeDown')}
                    />
                  </>
                )}
                {canMute && (
                  <MacMenuItem
                    icon={<VolumeX className="w-3.5 h-3.5" strokeWidth={1.8} aria-hidden />}
                    label={muteMenuItem(muted, muting).label}
                    disabled={device.state !== 'booted' || muteMenuItem(muted, muting).disabled || Boolean(held)}
                    reason={held ?? undefined}
                    onClick={onToggleMute}
                  />
                )}
                <MacMenuItem
                  icon={<Mic className="w-3.5 h-3.5" strokeWidth={1.8} aria-hidden />}
                  label={assistantButton(device).label}
                  disabled={!capabilities?.buttons || Boolean(held)}
                  reason={held ?? undefined}
                  onClick={() => onPressButton(assistantButton(device).button)}
                />
                <MacMenuSeparator />
                {canShake && (
                  <>
                    <MacMenuItem
                      icon={<Vibrate className="w-3.5 h-3.5" strokeWidth={1.8} aria-hidden />}
                      label="Shake"
                      shortcut="⌃⌘Z"
                      disabled={device.state !== 'booted' || Boolean(held)}
                      reason={held ?? undefined}
                      onClick={onShake}
                    />
                    <MacMenuSeparator />
                  </>
                )}
                {canTouchFingerprint && (
                  <>
                    <MacMenuItem
                      icon={<Fingerprint className="w-3.5 h-3.5" strokeWidth={1.8} aria-hidden />}
                      label="Touch Fingerprint Sensor"
                      disabled={device.state !== 'booted' || Boolean(held)}
                      reason={held ?? undefined}
                      onClick={onTouchFingerprint}
                    />
                    <MacMenuSeparator />
                  </>
                )}
                {onAddApps && (
                  <MacMenuItem
                    icon={<PackagePlus className="w-3.5 h-3.5" strokeWidth={1.8} aria-hidden />}
                    label="Add Apps…"
                    disabled={Boolean(held)}
                    reason={held ?? undefined}
                    onClick={onAddApps}
                  />
                )}
                {onImportMedia && (
                  <MacMenuItem
                    icon={<ImagePlus className="w-3.5 h-3.5" strokeWidth={1.8} aria-hidden />}
                    label="Import Media…"
                    disabled={Boolean(held)}
                    reason={held ?? undefined}
                    onClick={onImportMedia}
                  />
                )}
                {(onAddApps || onImportMedia) && <MacMenuSeparator />}
                <MacMenuItem
                  icon={<RefreshCw className="w-3.5 h-3.5" strokeWidth={1.8} aria-hidden />}
                  label="Reconnect"
                  disabled={device.state !== 'booted'}
                  onClick={onReconnect}
                />
                {device.kind !== 'physical' && device.state === 'shutdown' && device.canBoot && (
                  <MacMenuItem
                    icon={<Play className="w-3.5 h-3.5" strokeWidth={1.8} aria-hidden />}
                    label="Start"
                    disabled={Boolean(held)}
                    reason={held ?? undefined}
                    onClick={() => onBoot(device)}
                  />
                )}
                {onRestart && (
                  <MacMenuItem
                    icon={<RotateCcw className="w-3.5 h-3.5" strokeWidth={1.8} aria-hidden />}
                    label="Restart…"
                    disabled={Boolean(held)}
                    reason={held ?? undefined}
                    onClick={onRestart}
                  />
                )}
                {device.kind !== 'physical' && device.state === 'booted' && canShutdown && (
                  <MacMenuItem
                    icon={<Power className="w-3.5 h-3.5" strokeWidth={1.8} aria-hidden />}
                    label="Shut Down"
                    disabled={Boolean(held)}
                    reason={held ?? undefined}
                    onClick={() => onShutdown(device)}
                  />
                )}
                {onErase && (
                  <MacMenuItem
                    icon={<Eraser className="w-3.5 h-3.5" strokeWidth={1.8} aria-hidden />}
                    label="Erase All Content and Settings…"
                    disabled={Boolean(held)}
                    reason={held ?? undefined}
                    onClick={onErase}
                  />
                )}
                <MacMenuSeparator />
              </>
            )}
            <MacMenuItem
              icon={<Settings className="w-3.5 h-3.5" strokeWidth={1.8} aria-hidden />}
              label="Settings…"
              shortcut="⌘,"
              onClick={onOpenSettings}
            />
          </MacMenu>
        </div>

        <MacTooltip label={inspectorLabel} shortcut="⌥⌘I">
          <button
            id="button-tools"
            type="button"
            className="glass-button"
            aria-label={inspectorLabel}
            aria-controls="tools"
            aria-expanded={inspectorShown}
            aria-pressed={inspectorShown}
            hidden={!inspectorAvailable}
            onClick={onToggleInspector}
          >
            <Icon name="inspector" />
          </button>
        </MacTooltip>
      </div>
    </header>
  );
}
