// macOS-style pop-up menu select built on Base UI Select.
// Supports `inline` (borderless label + dual chevron like macOS Settings) and `boxed` (for forms).

import { Select } from '@base-ui/react/select';
import { Check, ChevronsUpDown } from 'lucide-react';
import { useMemo } from 'react';

export interface SelectOption {
  value: string;
  label: string;
  disabled?: boolean;
}

interface MacSelectProps {
  id?: string;
  value: string | null;
  options: readonly SelectOption[];
  placeholder?: string;
  disabled?: boolean;
  ariaLabel?: string;
  variant?: 'inline' | 'boxed';
  align?: 'start' | 'end';
  className?: string;
  onValueChange: (value: string) => void;
}

export function MacSelect({
  id,
  value,
  options,
  placeholder = 'Select…',
  disabled,
  ariaLabel,
  variant = 'boxed',
  align = 'end',
  className = '',
  onValueChange,
}: MacSelectProps) {
  const items = useMemo(
    () => options.map((opt) => ({ value: opt.value, label: opt.label })),
    [options],
  );
  const current = value !== null && options.some((opt) => opt.value === value) ? value : null;

  const triggerClasses = variant === 'inline'
    ? 'inline-flex items-center justify-end gap-1.5 min-w-0 max-w-full h-[24px] px-1.5 -mr-1.5 rounded-[6px] text-[12px] text-secondary hover:text-primary hover:bg-hover data-[popup-open]:bg-hover data-[popup-open]:text-primary disabled:opacity-40 transition-colors'
    : 'inline-flex items-center justify-between gap-1.5 min-w-0 h-[26px] px-2 rounded-[7px] border border-input-border bg-input-bg text-[12px] text-primary hover:border-strong-separator data-[popup-open]:border-accent disabled:opacity-40 transition-colors';

  return (
    <Select.Root
      items={items}
      value={current}
      disabled={disabled}
      modal={false}
      onValueChange={(next) => {
        if (next !== null) onValueChange(next);
      }}
    >
      <Select.Trigger
        id={id}
        aria-label={ariaLabel}
        className={`${triggerClasses} ${className}`.trim()}
      >
        <Select.Value
          placeholder={placeholder}
          className="truncate text-left data-[placeholder]:text-tertiary"
        />
        <Select.Icon className="flex-none text-secondary opacity-80">
          <ChevronsUpDown className="w-3.5 h-3.5" strokeWidth={1.85} aria-hidden />
        </Select.Icon>
      </Select.Trigger>
      <Select.Portal>
        <Select.Positioner
          align={align}
          alignItemWithTrigger={false}
          sideOffset={5}
          className="z-50 outline-none"
        >
          <Select.Popup className="mac-popover min-w-[144px] max-w-[260px] max-h-[260px] overflow-y-auto thin-scroll p-1 outline-none">
            <Select.List className="flex flex-col gap-px">
              {options.map((option) => (
                <Select.Item
                  key={option.value}
                  value={option.value}
                  disabled={option.disabled}
                  className="group flex items-center gap-2 min-h-[26px] px-2 py-1 rounded-[7px] text-[12px] text-primary select-none outline-none data-[highlighted]:bg-accent data-[highlighted]:text-on-accent data-[disabled]:opacity-40"
                >
                  <span className="flex items-center justify-center w-3.5 h-3.5 flex-none">
                    <Select.ItemIndicator>
                      <Check className="w-3.5 h-3.5" strokeWidth={2.2} aria-hidden />
                    </Select.ItemIndicator>
                  </span>
                  <Select.ItemText className="truncate">{option.label}</Select.ItemText>
                </Select.Item>
              ))}
            </Select.List>
          </Select.Popup>
        </Select.Positioner>
      </Select.Portal>
    </Select.Root>
  );
}
