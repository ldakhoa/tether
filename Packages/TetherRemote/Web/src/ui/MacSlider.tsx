// Use the scene’s refracting thumb, preserving the same commit boundary as Base UI.

import { GlassSlider, useHasGlassScene } from '@moerat/liquid-glass/react';
import { Slider } from '@base-ui/react/slider';

interface MacSliderProps {
  id?: string;
  value: number;
  min: number;
  max: number;
  step?: number;
  disabled?: boolean;
  ticks?: number;
  ariaLabel?: string;
  ariaValueText?: string;
  title?: string;
  className?: string;
  onValueChange: (value: number) => void;
  onValueCommitted?: (value: number) => void;
}

export function MacSlider({
  id,
  value,
  min,
  max,
  step = 1,
  disabled,
  ticks = 0,
  ariaLabel,
  ariaValueText,
  title,
  className = '',
  onValueChange,
  onValueCommitted,
}: MacSliderProps) {
  if (useHasGlassScene()) {
    return (
      <GlassSlider
        id={id}
        className={className}
        aria-label={ariaLabel}
        getValueText={ariaValueText ? () => ariaValueText : undefined}
        title={title}
        value={value}
        min={min}
        max={max}
        step={step}
        ticks={ticks > 1}
        disabled={disabled}
        onValueChange={onValueChange}
        onValueCommit={onValueCommitted}
      />
    );
  }
  const tickIndices = ticks > 1 ? Array.from({ length: ticks }, (_, index) => index) : null;

  return (
    <Slider.Root
      id={id}
      value={value}
      min={min}
      max={max}
      step={step}
      disabled={disabled}
      thumbAlignment="edge"
      title={title}
      className={`relative flex items-center min-w-0 ${disabled ? 'opacity-45' : ''} ${className}`.trim()}
      onValueChange={(next) => onValueChange(typeof next === 'number' ? next : next[0])}
      onValueCommitted={
        onValueCommitted
          ? (next) => onValueCommitted(typeof next === 'number' ? next : next[0])
          : undefined
      }
    >
      <Slider.Control className="mac-slider-control">
        <Slider.Track className="mac-slider-track">
          <Slider.Indicator className="mac-slider-indicator" />
          <Slider.Thumb
            aria-label={ariaLabel}
            aria-valuetext={ariaValueText}
            className="mac-slider-thumb"
          />
        </Slider.Track>
        {tickIndices && (
          <div className="mac-slider-ticks" aria-hidden="true">
            {tickIndices.map((tick) => (
              <span key={tick} className="mac-slider-tick" />
            ))}
          </div>
        )}
      </Slider.Control>
    </Slider.Root>
  );
}
