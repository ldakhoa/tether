// Shared macOS-style inspector building blocks: segmented control, grouped section, search field.

import { Search, X } from 'lucide-react';
import type { ReactNode } from 'react';

export function MacSegmentedControl<T extends string>({
  value,
  options,
  ariaLabel,
  onChange,
}: {
  value: T;
  options: readonly { value: T; label: string }[];
  ariaLabel: string;
  onChange: (value: T) => void;
}) {
  return (
    <div className="mac-segmented w-full" role="group" aria-label={ariaLabel}>
      {options.map((option) => (
        <button
          key={option.value}
          type="button"
          className="mac-segmented-item"
          aria-pressed={value === option.value}
          onClick={() => onChange(option.value)}
        >
          {option.label}
        </button>
      ))}
    </div>
  );
}

export function MacSection({
  title,
  titleId,
  action,
  children,
}: {
  title?: string;
  titleId?: string;
  action?: ReactNode;
  children: ReactNode;
}) {
  return (
    <section className="flex flex-col gap-1.5" aria-labelledby={titleId}>
      {(title || action) && (
        <div className="flex items-center justify-between gap-2 px-1">
          {title && (
            <h3
              id={titleId}
              className="text-[11px] font-semibold text-secondary tracking-[0.01em] truncate"
            >
              {title}
            </h3>
          )}
          {action}
        </div>
      )}
      <div className="mac-card">{children}</div>
    </section>
  );
}

export function MacSearchField({
  id,
  value,
  placeholder = 'Filter',
  ariaLabel,
  onChange,
  className = '',
}: {
  id?: string;
  value: string;
  placeholder?: string;
  ariaLabel: string;
  onChange: (value: string) => void;
  className?: string;
}) {
  return (
    <label
      className={`flex flex-1 items-center gap-1.5 min-w-0 h-[26px] px-2 rounded-[7px] border border-card-border bg-control text-secondary focus-within:border-accent focus-within:ring-2 focus-within:ring-accent/30 transition-colors ${className}`.trim()}
    >
      <Search className="w-3.5 h-3.5 flex-none opacity-75" strokeWidth={1.85} aria-hidden />
      <input
        id={id}
        type="search"
        value={value}
        placeholder={placeholder}
        aria-label={ariaLabel}
        spellCheck={false}
        autoComplete="off"
        onChange={(event) => onChange(event.target.value)}
        className="flex-1 min-w-0 bg-transparent border-0 outline-none text-[12px] text-primary placeholder:text-tertiary [&::-webkit-search-cancel-button]:hidden"
      />
      {value && (
        <button
          type="button"
          aria-label="Clear filter"
          onClick={() => onChange('')}
          className="flex items-center justify-center w-4 h-4 rounded-full bg-pressed text-secondary hover:text-primary transition-colors"
        >
          <X className="w-2.5 h-2.5" strokeWidth={2.4} aria-hidden />
        </button>
      )}
    </label>
  );
}
