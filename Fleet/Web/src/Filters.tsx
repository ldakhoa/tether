import { Popover } from '@base-ui/react/popover';
import { createContext, type ReactNode } from 'react';
import { Search, X } from 'lucide-react';
import { Button } from './components/ui/button.tsx';
import { Input } from './components/ui/input.tsx';
import { NativeSelect } from './components/ui/native-select.tsx';
import { cn } from './lib/utils.ts';
import type { SelectOption } from './dashboard.ts';

export const FilterShortcuts = createContext(false);

export function SearchField({ value, ariaLabel, placeholder, className, onChange, compact, group = 'main', shortcut = group === 'main' }: {
  shortcut?: boolean;
  compact?: boolean;
  group?: 'main' | 'apps' | 'members' | 'tokens' | 'hooks';
  value: string; ariaLabel: string; placeholder: string; className?: string; onChange: (words: string) => void;
}) {
  const hint = shortcut ? ariaLabel + (navigator.platform.startsWith('Mac') ? ' (⌘F)' : ' (Ctrl+F)') : ariaLabel;
  return <div className={cn('fleet-find', compact ? 'fleet-find-compact' : 'flex-1', className)}>
    <Search size={14} aria-hidden />
    <Input type="search" data-list-search={group} aria-keyshortcuts={shortcut ? 'Control+f Meta+f' : undefined}
      value={value} aria-label={ariaLabel} title={hint} placeholder={placeholder} autoComplete="off" spellCheck={false}
      onChange={event => onChange(event.target.value)}
      onKeyDown={event => {
        if (event.key !== 'Escape' || event.nativeEvent.isComposing || !(compact || value)) return;
        event.preventDefault();
        if (value) onChange('');
        if (compact) event.currentTarget.blur();
      }} />
    {value && <Button variant="ghost" size="icon-sm" aria-label={`Clear filter: ${ariaLabel}`}
      onClick={event => { event.currentTarget.parentElement?.querySelector('input')?.focus(); onChange(''); }}><X size={13} aria-hidden /></Button>}
  </div>;
}

export function Choice({ value, options, ariaLabel, className, onValueChange, disabled }: {
  disabled?: boolean;
  value: string | null; options: SelectOption[]; ariaLabel: string; className?: string; onValueChange: (value: string) => void;
}) {
  return <NativeSelect aria-label={ariaLabel} className={className} value={value ?? ''} disabled={disabled || !options.length}
    onChange={event => onValueChange(event.target.value)}>
    {value == null && <option value="" disabled>{ariaLabel}</option>}
    {options.map(option => <option key={option.value} value={option.value} disabled={option.disabled}>{option.label}</option>)}
  </NativeSelect>;
}

/** A single-choice filter that keeps every option visible. */
export function FilterTabs({ ariaLabel, options, value, onValueChange }: {
  ariaLabel: string; options: SelectOption[]; value: string; onValueChange: (value: string) => void;
}) {
  return <div className="fleet-tabs" role="group" aria-label={ariaLabel}>
    {options.map(option => <Button variant="tab" size="sm" key={option.value}
      aria-pressed={value === option.value} disabled={option.disabled}
      onClick={() => { if (value !== option.value) onValueChange(option.value); }}>{option.label}</Button>)}
  </div>;
}

export function FilterPopover({ name, icon, active, children }: { name: string; icon: ReactNode; active?: boolean; children: ReactNode }) {
  return <Popover.Root>
    <Popover.Trigger render={<Button variant="ghost" size="icon" aria-label={name} title={name}
      className={active ? 'bg-selection text-accent-text' : 'text-secondary aria-expanded:text-foreground'} />}>
      {icon}
    </Popover.Trigger>
    <Popover.Portal>
      <Popover.Positioner align="end" sideOffset={6} className="z-50">
        <Popover.Popup aria-label={name} initialFocus={type => type === 'keyboard'}
          className="fleet-filter-menu grid max-h-[var(--available-height)] w-64 max-w-[92vw] gap-0.5 overflow-y-auto rounded-xl border border-border bg-popover p-1 text-xs text-foreground shadow-lg">
          {children}
        </Popover.Popup>
      </Popover.Positioner>
    </Popover.Portal>
  </Popover.Root>;
}
