// Design Tools popover matching Tether Mac's DesignToolsPanel: Grid overlay, Rulers & Measure
// tool, and Compare with Design image overlay, built on Base UI Popover.

import { MacTooltip } from '../ui/MacTooltip.tsx';
import { Popover } from '@base-ui/react/popover';
import { ImagePlus, Trash2 } from 'lucide-react';
import type { DesignBlendMode, DesignToolsState } from '../types.ts';
import { DestructiveButton, MacSection } from '../ui/MacControls.tsx';
import { MacSelect } from '../ui/MacSelect.tsx';
import { MacSlider } from '../ui/MacSlider.tsx';
import { MacSwitch } from '../ui/MacSwitch.tsx';
import { Icon } from './Icon.tsx';
import { MagnifierCard } from './Magnifier.tsx';

interface DesignToolsPopoverProps {
  disabled: boolean;
  /** The trigger's tooltip, which says why when the tools are off. */
  help?: string;
  /** Sandboxed web content uses CSS pixels and cannot supply pixels to the loupe. */
  viewport?: boolean;
  state: DesignToolsState;
  onChange: (patch: Partial<DesignToolsState>) => void;
  onPickComparison: (file: File) => void;
  onClearComparison: () => void;
}

const SPACING_OPTIONS = [
  { value: '4', label: '4 pt' },
  { value: '8', label: '8 pt' },
  { value: '16', label: '16 pt' },
  { value: '24', label: '24 pt' },
  { value: '32', label: '32 pt' },
] as const;

const BLEND_OPTIONS = [
  { value: 'normal', label: 'Normal' },
  { value: 'difference', label: 'Difference' },
  { value: 'multiply', label: 'Multiply' },
] as const;

const GRID_SWATCHES = [
  { color: '#0a84ff', label: 'Blue', cls: 'bg-[#0a84ff]' },
  { color: '#32ade6', label: 'Cyan', cls: 'bg-[#32ade6]' },
  { color: '#ff2d55', label: 'Pink', cls: 'bg-[#ff2d55]' },
  { color: '#ff9f0a', label: 'Orange', cls: 'bg-[#ff9f0a]' },
  { color: '#30d158', label: 'Green', cls: 'bg-[#30d158]' },
  { color: '#ffffff', label: 'White', cls: 'bg-white' },
] as const;

export function DesignToolsPopover({
  disabled,
  help = 'Design Tools',
  viewport = false,
  state,
  onChange,
  onPickComparison,
  onClearComparison,
}: DesignToolsPopoverProps) {
  const isActive = state.showGrid
    || state.showRulers
    || state.measuring
    || state.magnifying
    || Boolean(state.comparisonUrl && state.comparisonVisible);

  return (
    <Popover.Root modal={false}>
      <MacTooltip label={help ?? 'Design Tools'}>
        <Popover.Trigger
          id="button-design-tools"
          type="button"
          disabled={disabled}
          aria-label="Design Tools"
          aria-pressed={isActive}
          className={`capsule-button ${isActive ? 'bg-accent text-on-accent hover:bg-accent-hover' : ''}`}
        >
          <Icon name="ruler" className="icon w-4 h-4" />
        </Popover.Trigger>
      </MacTooltip>

      <Popover.Portal>
        <Popover.Positioner align="end" sideOffset={8} className="z-50 outline-none">
          <Popover.Popup className="mac-popover w-[288px] thin-scroll p-3 flex flex-col gap-3 outline-none">
            <MacSection title="Grid">
              <div className="px-2.5 divide-y divide-separator">
                <div className="flex items-center justify-between gap-2 min-h-[34px] py-1">
                  <span className="text-[12px] text-primary">Show Grid</span>
                  <MacSwitch
                    ariaLabel="Show Grid"
                    checked={state.showGrid}
                    onCheckedChange={(showGrid) => onChange({ showGrid })}
                  />
                </div>
                <div className="flex items-center justify-between gap-2 min-h-[34px] py-1">
                  <span className="text-[12px] text-primary">Spacing</span>
                  <MacSelect
                    variant="inline"
                    ariaLabel="Grid spacing"
                    value={String(state.gridSpacing)}
                    options={viewport ? SPACING_OPTIONS.map(({ value }) => ({ value, label: `${value} px` })) : SPACING_OPTIONS}
                    onValueChange={(val) => onChange({ gridSpacing: Number(val) })}
                  />
                </div>
                <div className="flex items-center justify-between gap-2 min-h-[34px] py-1">
                  <span className="text-[12px] text-primary">Color</span>
                  <div className="flex items-center gap-1.5" role="radiogroup" aria-label="Grid color">
                    {GRID_SWATCHES.map((swatch) => {
                      const selected = state.gridColor.toLowerCase() === swatch.color;
                      return (
                        <button
                          key={swatch.color}
                          type="button"
                          role="radio"
                          aria-checked={selected}
                          aria-label={swatch.label}
                          title={swatch.label}
                          onClick={() => onChange({ gridColor: swatch.color })}
                          className={`w-4 h-4 rounded-full border border-black/25 transition-transform ${swatch.cls} ${
                            selected ? 'ring-2 ring-accent ring-offset-1 ring-offset-elevated scale-110' : 'opacity-80 hover:opacity-100'
                          }`}
                        />
                      );
                    })}
                  </div>
                </div>
                <div className="flex items-center justify-between gap-3 min-h-[34px] py-1">
                  <span className="text-[12px] text-primary">Opacity</span>
                  <div className="flex items-center gap-2 w-[54%]">
                    <MacSlider
                      min={10}
                      max={100}
                      step={5}
                      value={Math.round(state.gridOpacity * 100)}
                      ariaLabel="Grid opacity"
                      className="flex-1"
                      onValueChange={(pct) => onChange({ gridOpacity: pct / 100 })}
                    />
                    <span className="min-w-[3.2ch] text-[11px] text-secondary tabular-nums text-right">
                      {Math.round(state.gridOpacity * 100)}%
                    </span>
                  </div>
                </div>
              </div>
            </MacSection>

            <MacSection title="Measure">
              <div className="px-2.5 divide-y divide-separator">
                <div className="flex items-center justify-between gap-2 min-h-[34px] py-1">
                  <span className="text-[12px] text-primary">Show Rulers</span>
                  <MacSwitch
                    ariaLabel="Show Rulers"
                    checked={state.showRulers}
                    onCheckedChange={(showRulers) => onChange({ showRulers })}
                  />
                </div>
                <div className="py-1.5 flex flex-col gap-1">
                  <div className="flex items-center justify-between gap-2 min-h-[28px]">
                    <span className="text-[12px] text-primary">Measure</span>
                    <MacSwitch
                      ariaLabel="Measure tool"
                      checked={state.measuring}
                      onCheckedChange={(measuring) => onChange(measuring ? { measuring, magnifying: false } : { measuring })}
                    />
                  </div>
                  <p className="text-[10.5px] leading-snug text-tertiary">
                    {viewport
                      ? 'Drag to measure in CSS pixels. Input to the preview is blocked while measuring.'
                      : 'Drag across the screen to measure in points. Clicks do not reach the device while active.'}
                  </p>
                </div>
              </div>
            </MacSection>

            {!viewport && (
              <MacSection title="Magnifier">
                <MagnifierCard
                  magnifying={state.magnifying}
                  onMagnifyingChange={(magnifying) => onChange(magnifying ? { magnifying, measuring: false } : { magnifying })}
                />
              </MacSection>
            )}

            <MacSection title="Compare with Design">
              <div className="px-2.5 py-2 flex flex-col gap-2">
                {!state.comparisonUrl ? (
                  <label className="push-button small w-full cursor-default">
                    <ImagePlus className="w-3.5 h-3.5" strokeWidth={1.85} aria-hidden />
                    Choose Design Image…
                    <input
                      type="file"
                      className="visually-hidden"
                      accept="image/png,image/jpeg,image/webp,image/svg+xml"
                      onChange={(event) => {
                        const file = event.target.files?.[0];
                        if (file) onPickComparison(file);
                        event.target.value = '';
                      }}
                    />
                  </label>
                ) : (
                  <div className="flex flex-col divide-y divide-separator -my-1">
                    <div className="flex items-center justify-between gap-2 min-h-[34px] py-1">
                      <span className="text-[11.5px] text-primary truncate" title={state.comparisonName}>
                        {state.comparisonName}
                      </span>
                      <div className="flex items-center gap-1.5 flex-none">
                        <MacSwitch
                          ariaLabel="Show comparison overlay"
                          checked={state.comparisonVisible}
                          onCheckedChange={(comparisonVisible) => onChange({ comparisonVisible })}
                        />
                        <DestructiveButton icon={Trash2} className="size-6!" aria-label="Remove design image"
                          title="Remove" onClick={onClearComparison} />
                      </div>
                    </div>

                    <div className="flex items-center justify-between gap-3 min-h-[34px] py-1">
                      <span className="text-[12px] text-primary">Opacity</span>
                      <div className="flex items-center gap-2 w-[54%]">
                        <MacSlider
                          min={0}
                          max={100}
                          step={5}
                          value={Math.round(state.comparisonOpacity * 100)}
                          ariaLabel="Comparison opacity"
                          className="flex-1"
                          onValueChange={(pct) => onChange({ comparisonOpacity: pct / 100 })}
                        />
                        <span className="min-w-[3.2ch] text-[11px] text-secondary tabular-nums text-right">
                          {Math.round(state.comparisonOpacity * 100)}%
                        </span>
                      </div>
                    </div>

                    <div className="flex items-center justify-between gap-2 min-h-[34px] py-1">
                      <span className="text-[12px] text-primary">Blend</span>
                      <MacSelect
                        variant="inline"
                        ariaLabel="Blend mode"
                        value={state.comparisonBlend}
                        options={BLEND_OPTIONS}
                        onValueChange={(val) => onChange({ comparisonBlend: val as DesignBlendMode })}
                      />
                    </div>
                  </div>
                )}
              </div>
            </MacSection>
          </Popover.Popup>
        </Popover.Positioner>
      </Popover.Portal>
    </Popover.Root>
  );
}
