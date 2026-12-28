// macOS-style pop-up menu select built on Base UI Select.
// Supports `inline` for compact rows, `form` for grouped settings, `boxed` for full-width choices,
// `popup` (the Mac inspector's pop-up button: the choice in primary text and a small grey chevron
// chip, no accent, for a filter field's trailing end or a header),
// and options under headings (`groups`) like a pop-up button's menu sections.

import { Select } from '@base-ui/react/select';
import { Check, ChevronsUpDown } from 'lucide-react';
import { useMemo, useRef } from 'react';
import type { RefObject } from 'react';

export interface SelectOption {
  value: string;
  label: string;
  disabled?: boolean;
}

export interface SelectGroup {
  label: string;
  options: readonly SelectOption[];
}

interface MacSelectProps {
  id?: string;
  value: string | null;
  /** The options, or nothing when `groups` gives them under headings. */
  options?: readonly SelectOption[];
  groups?: readonly SelectGroup[];
  placeholder?: string;
  disabled?: boolean;
  ariaLabel?: string;
  variant?: 'inline' | 'form' | 'boxed' | 'popup';
  align?: 'start' | 'end';
  className?: string;
  /** Where the menu goes instead of the page body: a modal dialog, so the menu is not inert. */
  container?: RefObject<HTMLElement | null>;
  onValueChange: (value: string) => void;
}

export function MacSelect({
  id,
  value,
  options: plainOptions,
  groups,
  placeholder = 'Select…',
  disabled,
  ariaLabel,
  variant = 'boxed',
  align = 'end',
  className = '',
  container,
  onValueChange,
}: MacSelectProps) {
  // A popup outside a modal dialog would be inert. Nested forms can inherit the nearest dialog.
  const dialog = useRef<HTMLDialogElement | null>(null);
  const options = useMemo(
    () => groups ? groups.flatMap((group) => group.options) : plainOptions ?? [],
    [groups, plainOptions],
  );
  const items = useMemo(
    () => options.map((opt) => ({ value: opt.value, label: opt.label })),
    [options],
  );
  // An empty string is a real choice (All Levels, Unchanged, Device Default).
  // Base UI otherwise treats it as a missing selection and shows the placeholder.
  const selected = options.find(opt => opt.value === value);

  const triggerClasses = {
    form: 'inline-flex items-center justify-end gap-2.5 min-w-0 max-w-full h-6 pl-2 rounded-full text-[13px] text-primary hover:bg-hover data-[popup-open]:bg-hover disabled:opacity-40 transition-colors',
    inline: 'inline-flex items-center justify-end gap-1.5 min-w-0 max-w-full h-[24px] px-1.5 -mr-1.5 rounded-[6px] text-[12px] text-secondary hover:text-primary hover:bg-hover data-[popup-open]:bg-hover data-[popup-open]:text-primary disabled:opacity-40 transition-colors',
    boxed: 'push-button justify-between gap-1.5 min-w-0 px-2.5 data-[popup-open]:bg-pressed',
    popup: 'mac-popup-button inline-flex flex-none items-center gap-1.5 min-w-0 max-w-full h-[22px] pl-1.5 pr-[3px] rounded-[6px] border-0 bg-transparent text-[12px] text-primary hover:bg-hover data-[popup-open]:bg-hover disabled:opacity-40 transition-colors',
  }[variant];
  const iconClasses = variant === 'popup'
    ? 'grid place-items-center flex-none w-[16px] h-[17px] rounded-[5px] bg-pressed text-secondary'
    : variant === 'form'
      ? 'grid place-items-center flex-none size-5 rounded-full bg-pressed text-primary'
      : 'flex-none text-secondary opacity-80';

  return (
    <Select.Root
      items={items}
      value={selected?.value ?? null}
      disabled={disabled}
      modal={false}
      onValueChange={(next) => {
        if (next !== null) onValueChange(next);
      }}
    >
      <Select.Trigger
        ref={element => { dialog.current = element?.closest('dialog') ?? null; }}
        id={id}
        aria-label={ariaLabel}
        className={`${triggerClasses} ${className}`.trim()}
      >
        <Select.Value className={selected ? 'truncate text-left' : 'truncate text-left text-tertiary'}>
          {selected?.label ?? placeholder}
        </Select.Value>
        <Select.Icon className={iconClasses}>
          <ChevronsUpDown className={variant === 'popup' ? 'size-3' : 'size-3.5'} strokeWidth={variant === 'inline' ? 1.85 : 2.1} aria-hidden />
        </Select.Icon>
      </Select.Trigger>
      <Select.Portal container={container ?? dialog}>
        <Select.Positioner
          align={align}
          alignItemWithTrigger={false}
          sideOffset={5}
          positionMethod="fixed"
          className="z-50 outline-none"
        >
          <Select.Popup className="mac-popover mac-menu thin-scroll">
            {groups
              ? groups.map((group, index) => (
                <Select.Group key={group.label || index}>
                  {index > 0 && <div className="h-px my-1 mx-2 bg-separator" aria-hidden />}
                  {group.label && (
                    <Select.GroupLabel className="px-2 pt-1 pb-0.5 text-[11px] font-semibold text-secondary select-none">
                      {group.label}
                    </Select.GroupLabel>
                  )}
                  {group.options.map(renderItem)}
                </Select.Group>
              ))
              : options.map(renderItem)}
          </Select.Popup>
        </Select.Positioner>
      </Select.Portal>
    </Select.Root>
  );
}

function renderItem(option: SelectOption) {
  return (
    <Select.Item
      key={option.value}
      value={option.value}
      disabled={option.disabled}
      className="mac-menu-item"
    >
      <span className="flex items-center justify-center w-3.5 h-3.5 flex-none">
        <Select.ItemIndicator>
          <Check className="w-3.5 h-3.5" strokeWidth={2.2} aria-hidden />
        </Select.ItemIndicator>
      </span>
      <Select.ItemText className="truncate">{option.label}</Select.ItemText>
    </Select.Item>
  );
}
