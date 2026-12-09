// Device Info & Session inspector tab matching Tether Mac's Info pane: hardware & OS metadata,
// active foldable posture, screen resolution, live stream metrics, and Reconnect / Boot / Shut Down.

import { Check, Copy, Play, Power, RefreshCw } from 'lucide-react';
import { useState } from 'react';
import { describeState } from '../lib/devices.ts';
import { postureAngle } from '../lib/frame.ts';
import type { Device, MirrorStatisticsView, MirrorView } from '../types.ts';
import { MacSection } from '../ui/MacControls.tsx';
import { MacTooltip } from '../ui/MacTooltip.tsx';

interface DeviceInfoProps {
  device: Device | null;
  mirrorView: MirrorView;
  stats: MirrorStatisticsView | null;
  booting: boolean;
  canShutdown: boolean;
  shuttingDown: boolean;
  onReconnect: () => void;
  onBoot: (device: Device) => void;
  onShutdown: (device: Device) => void;
}

const PLATFORM_NAMES: Record<Device['platform'], string> = {
  ios: 'iOS',
  ipadOs: 'iPadOS',
  watchOs: 'watchOS',
  tvOs: 'tvOS',
  visionOs: 'visionOS',
  android: 'Android',
};

const CONNECTION_NAMES: Record<Device['kind'], string> = {
  simulator: 'Simulator',
  emulator: 'Android Emulator',
  physical: 'Physical device',
};

const MIRROR_STATUS_LABELS: Record<MirrorView['status'], string> = {
  live: 'Live',
  starting: 'Connecting…',
  ended: 'Can’t Connect',
  idle: 'Stopped',
};

const POSTURE_LABELS: Record<string, string> = {
  closed: 'Cover',
  halfOpen: 'Half Open',
  open: 'Inner',
};

function formatScreenInfo(view: MirrorView, device: Device): string | null {
  const info = view.info;
  if (!info || !info.pointWidth || !info.pointHeight) return null;
  const turned = view.orientation === 'landscapeLeft' || view.orientation === 'landscapeRight';
  const ptW = Math.round(turned ? info.pointHeight : info.pointWidth);
  const ptH = Math.round(turned ? info.pointWidth : info.pointHeight);
  const pxW = Math.round(turned ? info.height : info.width);
  const pxH = Math.round(turned ? info.width : info.height);
  const scale = info.pointWidth > 0 ? Math.round((info.width / info.pointWidth) * 10) / 10 : 0;
  const unit = device.platform === 'android' ? 'dp' : 'pt';
  const density = scale > 0
    ? (device.platform === 'android' ? `, ${Math.round(scale * 160)} dpi` : `, @${scale}x`)
    : '';
  return `${ptW} × ${ptH} ${unit}, ${pxW} × ${pxH} px${density}`;
}

function identifierLabel(device: Device): string {
  if (device.platform !== 'android') return 'UDID';
  return device.kind === 'emulator' ? 'AVD Name' : 'ADB Serial';
}

function InfoRow({ label, value, mono = false, action }: {
  label: string;
  value: string;
  mono?: boolean;
  action?: React.ReactNode;
}) {
  return (
    <div className="flex items-baseline justify-between gap-3 py-2 px-3">
      <span className="text-[12px] text-primary flex-none">{label}</span>
      <div className="flex items-center justify-end gap-1.5 min-w-0">
        <span
          className={`text-right text-secondary break-all select-text ${mono ? 'font-mono text-[10.5px]' : 'text-[12px] tabular-nums'}`}
        >
          {value}
        </span>
        {action}
      </div>
    </div>
  );
}

export function DeviceInfo({
  device,
  mirrorView,
  stats,
  booting,
  canShutdown,
  shuttingDown,
  onReconnect,
  onBoot,
  onShutdown,
}: DeviceInfoProps) {
  const [copiedId, setCopiedId] = useState(false);

  if (!device) {
    return (
      <p className="px-1 py-3 text-[12px] text-secondary">
        Choose a device in the sidebar to see its details.
      </p>
    );
  }

  const isSelectedMirror = mirrorView.deviceId === device.id;
  const screenText = isSelectedMirror ? formatScreenInfo(mirrorView, device) : null;
  const posture = isSelectedMirror ? mirrorView.posture : null;
  const angle = postureAngle(posture);
  const displayText = posture
    ? [POSTURE_LABELS[posture.posture] ?? posture.posture, angle !== undefined ? `${Math.round(angle)}°` : null]
      .filter(Boolean)
      .join(' · ')
    : null;

  const caps = isSelectedMirror ? mirrorView.capabilities : undefined;
  const inputLabels = caps
    ? [
      caps.touch ? (caps.multiTouch ? 'Multi-touch' : 'Touch') : null,
      caps.keyboard ? 'Keyboard' : null,
      caps.buttons ? 'Buttons' : null,
      caps.rotation ? 'Rotation' : null,
    ].filter((item): item is string => Boolean(item))
    : [];

  function copyIdentifier() {
    if (!device) return;
    navigator.clipboard?.writeText(device.id).then(() => {
      setCopiedId(true);
      setTimeout(() => setCopiedId(false), 1600);
    }).catch(() => {});
  }

  return (
    <div className="flex flex-1 flex-col gap-3.5 min-h-0 overflow-y-auto thin-scroll pb-3">
      <MacSection title="Device">
        <div className="divide-y divide-separator">
          <InfoRow label="Name" value={device.name} />
          {device.modelName && <InfoRow label="Model" value={device.modelName} />}
          <InfoRow
            label={PLATFORM_NAMES[device.platform] ?? device.platform}
            value={device.osVersion || '—'}
          />
          {displayText && <InfoRow label="Display" value={displayText} />}
          {screenText && <InfoRow label="Screen" value={screenText} />}
          <InfoRow label="Connection" value={CONNECTION_NAMES[device.kind] ?? device.kind} />
          <InfoRow
            label={identifierLabel(device)}
            value={device.id}
            mono
            action={(
              <MacTooltip label={copiedId ? 'Copied' : `Copy ${identifierLabel(device)}`}>
                <button
                  type="button"
                  aria-label={`Copy ${identifierLabel(device)}`}
                  onClick={copyIdentifier}
                  className="grid place-items-center flex-none w-5 h-5 rounded-[5px] text-tertiary hover:text-primary hover:bg-hover transition-colors"
                >
                  {copiedId
                    ? <Check className="w-3 h-3 text-success" strokeWidth={2.2} aria-hidden />
                    : <Copy className="w-3 h-3" strokeWidth={1.8} aria-hidden />}
                </button>
              </MacTooltip>
            )}
          />
        </div>
      </MacSection>

      {device.state === 'unavailable' && device.unavailabilityReason && (
        <MacSection title="Status">
          <InfoRow label="Problem" value={device.unavailabilityReason} />
        </MacSection>
      )}

      <MacSection title="Session">
        <div className="divide-y divide-separator">
          <InfoRow
            label="Status"
            value={device.state === 'booted' && isSelectedMirror
              ? MIRROR_STATUS_LABELS[mirrorView.status]
              : describeState(device)}
          />
          {device.state === 'booted' && isSelectedMirror && (
            <>
              {mirrorView.info && (
                <InfoRow
                  label="Mirror"
                  value={mirrorView.isModel3D ? '3D Foldable (WebGL2)'
                    : mirrorView.info.codec === 'mjpeg' ? 'MJPEG' : 'H.264 (WebCodecs)'}
                />
              )}
              {stats && (
                <>
                  <InfoRow label="Frame rate" value={`${Math.round(stats.fps)} fps`} />
                  {stats.latencyMedianMs !== undefined && (
                    <InfoRow
                      label="Latency"
                      value={stats.latencyP95Ms !== undefined
                        ? `${Math.round(stats.latencyMedianMs)} ms (p95 ${Math.round(stats.latencyP95Ms)} ms)`
                        : `${Math.round(stats.latencyMedianMs)} ms`}
                    />
                  )}
                  <InfoRow label="Bitrate" value={`${stats.bitrateMbps.toFixed(1)} Mb/s`} />
                  {stats.roundTripMs !== undefined && (
                    <InfoRow label="Round trip" value={`${stats.roundTripMs.toFixed(1)} ms`} />
                  )}
                </>
              )}
              {inputLabels.length > 0 && (
                <InfoRow label="Input" value={inputLabels.join(', ')} />
              )}
            </>
          )}
        </div>
      </MacSection>

      <div className="mac-card p-2 flex flex-wrap items-center gap-1.5">
        {device.state === 'booted' && (
          <button
            type="button"
            className="push-button small flex-1"
            onClick={onReconnect}
          >
            <RefreshCw className="w-3 h-3" strokeWidth={2} aria-hidden />
            Reconnect
          </button>
        )}
        {device.state === 'shutdown' && device.canBoot && (
          <button
            type="button"
            className="push-button small primary flex-1"
            disabled={booting}
            onClick={() => onBoot(device)}
          >
            <Play className="w-3 h-3 fill-current" strokeWidth={1.8} aria-hidden />
            {booting ? 'Starting…' : 'Boot'}
          </button>
        )}
        {device.state === 'booted' && device.kind !== 'physical' && canShutdown && (
          <button
            type="button"
            className="push-button small text-error"
            disabled={shuttingDown}
            onClick={() => onShutdown(device)}
          >
            <Power className="w-3 h-3" strokeWidth={2} aria-hidden />
            {shuttingDown ? 'Shutting Down…' : 'Shut Down'}
          </button>
        )}
      </div>
    </div>
  );
}
