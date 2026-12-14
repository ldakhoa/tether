import { Search, X } from 'lucide-react';
import { Button } from './components/ui/button.tsx';
import { Input } from './components/ui/input.tsx';
import { NativeSelect } from './components/ui/native-select.tsx';
import { cn } from './lib/utils.ts';
import type { SelectOption } from './dashboard.ts';

export function SearchField({ value, ariaLabel, placeholder, className, onChange }: {
  value: string; ariaLabel: string; placeholder: string; className?: string; onChange: (words: string) => void;
}) {
  return <div className={cn('relative min-w-0 flex-1', className)}>
    <Search aria-hidden className="pointer-events-none absolute top-1/2 left-2.5 size-3.5 -translate-y-1/2 text-muted-foreground" />
    <Input type="search" value={value} aria-label={ariaLabel} placeholder={placeholder} autoComplete="off" spellCheck={false}
      className="px-8 [&::-webkit-search-cancel-button]:hidden" onChange={event => onChange(event.target.value)}
      onKeyDown={event => {
        if (event.key !== 'Escape' || event.nativeEvent.isComposing || !value) return;
        event.preventDefault();
        onChange('');
      }} />
    {value && <Button variant="ghost" size="icon-sm" aria-label="Clear Filter" className="absolute top-0.5 right-0.5"
      onClick={() => onChange('')}><X size={13} aria-hidden /></Button>}
  </div>;
}

export function Choice({ value, options, ariaLabel, className, onValueChange }: {
  value: string | null; options: SelectOption[]; ariaLabel: string; className?: string; onValueChange: (value: string) => void;
}) {
  return <NativeSelect aria-label={ariaLabel} className={className} value={value ?? ''} disabled={!options.length}
    onChange={event => onValueChange(event.target.value)}>
    {value == null && <option value="" disabled>{ariaLabel}</option>}
    {options.map(option => <option key={option.value} value={option.value} disabled={option.disabled}>{option.label}</option>)}
  </NativeSelect>;
}
