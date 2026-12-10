// A macOS-style stepper: the value and a pair of small buttons that move it one step.

import { ChevronDown, ChevronUp } from 'lucide-react';

interface MacStepperProps {
  label: string;
  value: number;
  min: number;
  max: number;
  disabled?: boolean;
  onValueChange: (value: number) => void;
}

export function MacStepper({ label, value, min, max, disabled, onValueChange }: MacStepperProps) {
  return (
    <div className="flex items-center justify-between gap-2 min-h-[34px] py-1" role="group" aria-label={label}>
      <span className={`text-[12px] ${disabled ? 'text-tertiary' : 'text-primary'}`}>{label}</span>
      <span className="inline-flex items-center gap-2">
        <output className="text-[12px] text-secondary tabular-nums">{value}</output>
        <span className="mac-stepper">
          <button
            type="button"
            aria-label={`Increase ${label}`}
            disabled={disabled || value >= max}
            onClick={() => onValueChange(value + 1)}
          >
            <ChevronUp className="w-2.5 h-2.5" strokeWidth={2.6} aria-hidden />
          </button>
          <button
            type="button"
            aria-label={`Decrease ${label}`}
            disabled={disabled || value <= min}
            onClick={() => onValueChange(value - 1)}
          >
            <ChevronDown className="w-2.5 h-2.5" strokeWidth={2.6} aria-hidden />
          </button>
        </span>
      </span>
    </div>
  );
}
