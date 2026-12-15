import { Search, X } from 'lucide-react';
import { createContext, useContext } from 'react';
import { Button } from './components/ui/button.tsx';
import { Input } from './components/ui/input.tsx';
import { NativeSelect } from './components/ui/native-select.tsx';
import { cn } from './lib/utils.ts';
import type { SelectOption } from './dashboard.ts';

export const FilterShortcuts = createContext(false);

export function SearchField({ value, ariaLabel, placeholder, className, onChange, group = 'main', shortcut = group === 'main' }: {
  shortcut?: boolean;
  group?: 'main' | 'apps' | 'members' | 'tokens' | 'hooks';
  value: string; ariaLabel: string; placeholder: string; className?: string; onChange: (words: string) => void;
}) {
  const enabled = useContext(FilterShortcuts);
  return <div className={cn('relative min-w-0 flex-1', className)}>
    <Search aria-hidden className="pointer-events-none absolute top-1/2 left-2.5 size-3.5 -translate-y-1/2 text-muted-foreground" />
    <Input type="search" data-list-search={group} aria-keyshortcuts={enabled && shortcut ? '/' : undefined}
      value={value} aria-label={ariaLabel} placeholder={placeholder} autoComplete="off" spellCheck={false}
      className="px-8 [&::-webkit-search-cancel-button]:hidden" onChange={event => onChange(event.target.value)}
      onKeyDown={event => {
        if (event.key !== 'Escape' || event.nativeEvent.isComposing || !value) return;
        event.preventDefault();
        onChange('');
      }} />
    {!value && shortcut && <kbd aria-hidden className="pointer-events-none absolute top-1/2 right-2 hidden -translate-y-1/2 rounded border border-border px-1.5 text-[11px] text-muted-foreground md:block">/</kbd>}
    {value && <Button variant="ghost" size="icon-sm" aria-label={`Clear filter: ${ariaLabel}`} className="absolute top-0.5 right-0.5"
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
