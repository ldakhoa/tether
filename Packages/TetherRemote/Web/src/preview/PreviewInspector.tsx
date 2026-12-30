// Use the same inspector as a paired browser, populated from the current sandboxed app.
import { useState, type ComponentProps, type ReactNode } from 'react';
import { AppRow, appBadgeStyle } from '../components/AppRow.tsx';
import { Icon } from '../components/Icon.tsx';
import { Inspector } from '../components/Inspector.tsx';
import { InfoRow, SettingLabel, SettingSwitch } from '../components/InspectorRows.tsx';
import { ThemeGrid } from '../components/ThemeGrid.tsx';
import { onlyScheme, readThemeSettings, setPageTheme, themeById, type ThemeMode } from '../lib/pageTheme.ts';
import { copyText } from '../lib/saving.ts';
import type { LogEntry } from '../lib/tools.ts';
import { MacCollapsibleCard } from '../ui/MacCollapsible.tsx';
import { MacFilterField, MacSection, MacSegmentedControl } from '../ui/MacControls.tsx';
import { previewTabs } from './diagnostics.ts';
import type { DeviceSize, Source } from './preview.ts';
import { PreviewLogs, PreviewNetwork } from './PreviewDiagnostics.tsx';

function Appearance() {
  const [theme, setTheme] = useState(() => readThemeSettings());
  const selected = themeById(theme.themeId);
  function change(themeId: string, mode: ThemeMode) {
    setPageTheme(themeId, mode);
    setTheme({ themeId, mode });
  }
  return (
    <MacCollapsibleCard title="Tether Appearance" icon={<Icon name="appearance" className="icon size-4" />}>
      <MacSegmentedControl<ThemeMode> ariaLabel="Appearance" value={theme.mode}
        disabled={onlyScheme(selected) !== null && !selected.isDefault}
        options={[{ value: 'system', label: 'System' }, { value: 'light', label: 'Light' }, { value: 'dark', label: 'Dark' }]}
        onChange={mode => change(theme.themeId, mode)} />
      <ThemeGrid themeId={theme.themeId} themeMode={theme.mode} onChange={id => change(id, theme.mode)} />
    </MacCollapsibleCard>
  );
}

interface SettingsProps {
  swift: boolean;
  device: DeviceSize;
  changeDevice: (device: DeviceSize) => void;
  landscape: boolean;
  rotate: () => void;
  frame: boolean;
  setFrame: (enabled: boolean) => void;
  disabled: boolean;
  dimensions: string;
  zoomButtons?: ReactNode;
  design: ReactNode;
}

export function PreviewSettings({
  swift, device, changeDevice, landscape, rotate, frame, setFrame, disabled, dimensions, zoomButtons, design,
}: SettingsProps) {
  return (
    <div className="flex flex-1 flex-col gap-2.5 min-h-0 overflow-y-auto thin-scroll pb-2">
      <section className="mac-card px-2.5 divide-y divide-separator" aria-label="Display">
        {swift ? (
          <p className="py-2.5 text-[12px] text-secondary">
            Choose the device and orientation in the SwiftUI viewer. Measurements include its controls.
          </p>
        ) : (
          <>
            <div className="py-2">
              <MacSegmentedControl<DeviceSize> ariaLabel="Device" value={device} disabled={disabled}
                options={[{ value: 'phone', label: 'iPhone' }, { value: 'tablet', label: 'iPad' }]}
                onChange={changeDevice} />
            </div>
            <SettingSwitch label="Device Frame" icon="android-frame" value={frame} busy={disabled} onApply={setFrame} />
            <SettingSwitch label="Landscape" icon="rotate" value={landscape} busy={disabled} onApply={rotate} />
          </>
        )}
        <div className="flex items-center justify-between min-h-[35px]">
          <SettingLabel icon="borders" label="Viewport" />
          <span className="text-[11.5px] text-secondary tabular-nums">{dimensions} px</span>
        </div>
        {zoomButtons && <div className="flex items-center justify-between gap-1 py-2">
          <SettingLabel icon="magnifier" label="Zoom" /> {zoomButtons}
        </div>}
      </section>
      <MacCollapsibleCard title="Design" icon={<Icon name="ruler" className="icon size-4" />}>
        {design}
      </MacCollapsibleCard>
      <Appearance />
    </div>
  );
}

interface AppProps {
  source: Source;
  running: boolean;
  busy: boolean;
  launch: () => void;
  quit: () => void;
}

function PreviewApp({ source, running, busy, launch, quit }: AppProps) {
  const [filter, setFilter] = useState('');
  const [message, setMessage] = useState('');
  const matches = [source.name, source.build].some(text => text.toLowerCase().includes(filter.trim().toLowerCase()));
  return (
    <>
      <div className="inspector-bar flex flex-none items-center gap-1.5">
        <MacFilterField value={filter} onChange={setFilter} placeholder="Filter" ariaLabel="Filter apps" />
      </div>
      <div className="mac-card inspector-list flex flex-col min-h-0 overflow-hidden">
        <ul id="apps-list" aria-label="Apps" className="flex-1 min-h-0 p-1 overflow-y-auto thin-scroll list-none">
          {matches ? (
            <AppRow app={{ name: source.name, bundleId: source.build, running }} badgeClass={appBadgeStyle(source.build)}
              isAndroid={false} canLaunch canQuit launching={busy} quitting={busy}
              onLaunch={launch} onQuit={quit} copyIDLabel="Copy Build ID"
              onCopyID={async () => setMessage(await copyText(source.build) ? 'Copied build ID.' : 'Couldn’t copy build ID.')} />
          ) : <li className="px-2.5 py-6 text-center text-[11.5px] text-secondary">No matching apps.</li>}
        </ul>
      </div>
      <p role="status" className="text-[11px] text-secondary px-1">
        {message || (running ? 'Relaunching resets the app. Review notes stay in this tab.' : 'Stopped')}
      </p>
    </>
  );
}

interface PreviewInspectorProps extends AppProps {
  shown: boolean;
  activeTab: string;
  showTab: (tab: string) => void;
  onResizeStart: ComponentProps<typeof Inspector>['onResizeStart'];
  settings: ReactNode;
  review: ReactNode;
  label: string;
  dimensions: string;
  scale: number;
  logs: LogEntry[];
}

export function PreviewInspector({
  shown, activeTab, showTab, onResizeStart, settings, review, label, dimensions, scale, logs, ...app
}: PreviewInspectorProps) {
  const { source, running } = app;
  const swift = source.kind === 'swift';
  const panels: Record<string, ReactNode> = {
    settings,
    info: (
      <div className="flex flex-1 flex-col gap-3.5 min-h-0 overflow-y-auto thin-scroll pb-3">
        <MacSection title="Display">
          <div className="divide-y divide-separator">
            <InfoRow label="Device" value={label} />
            <InfoRow label="Viewport" value={dimensions + ' px'} />
            <InfoRow label="Zoom" value={Math.round(scale * 100) + '%'} />
          </div>
        </MacSection>
        <MacSection title="Session">
          <div className="divide-y divide-separator">
            <InfoRow label="App" value={source.name} />
            <InfoRow label="Status" value={running ? 'Running' : 'Stopped'} />
            <InfoRow label="Source" value={swift ? 'SwiftUI · WebAssembly' : source.kind === 'demo' ? 'WebAssembly sample' : 'Local HTML'} />
            <InfoRow label="Build" mono value={source.build} />
            {swift && <a className="block p-3 text-[12px] text-accent-text" target="_blank" rel="noreferrer" href="/licenses.txt">Preview licenses</a>}
          </div>
        </MacSection>
      </div>
    ),
    apps: <PreviewApp {...app} />,
    logs: <PreviewLogs logs={logs} active={shown && activeTab === 'logs'} />,
    network: <PreviewNetwork active={shown && activeTab === 'network'} />,
    review,
  };
  return (
    <Inspector label="Debugging tools" shown={shown} visibleTabs={previewTabs} activeTab={activeTab}
      showTab={showTab} onResizeStart={onResizeStart}>
      {previewTabs.map(({ id }) => (
        <section id={'panel-' + id} role="tabpanel" key={id} data-tab={id} aria-labelledby={'tab-' + id}
          hidden={activeTab !== id} className="inspector-panel flex flex-1 flex-col gap-2 min-h-0 px-3">
          {panels[id]}
        </section>
      ))}
    </Inspector>
  );
}
