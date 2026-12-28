// Shared macOS-style inspector building blocks: segmented control, grouped section, filter field.

import { ListFilter, X, type LucideIcon } from 'lucide-react';
import type { ComponentProps, ReactNode, Ref } from 'react';

/** Destructive actions keep the standard button surface. The symbol and label carry the warning. */
export function DestructiveButton({ icon: Icon, className = '', children, ...props }:
  ComponentProps<'button'> & { icon: LucideIcon }) {
  return (
    <button type="button" {...props}
      className={`push-button destructive text-error ${children == null ? 'min-w-0! size-[26px] shrink-0 p-0!' : ''} ${className}`.trim()}>
      <Icon className="size-3.5 shrink-0" strokeWidth={2} aria-hidden />
      {children}
    </button>
  );
}

export function MacSegmentedControl<T extends string>({
  value,
  options,
  ariaLabel,
  disabled = false,
  onChange,
}: {
  value: T;
  options: readonly { value: T; label: string }[];
  ariaLabel: string;
  disabled?: boolean;
  onChange: (value: T) => void;
}) {
  return (
    <div className="mac-segmented w-full" role="group" aria-label={ariaLabel} aria-disabled={disabled || undefined}>
      {options.map((option) => (
        <button
          key={option.value}
          type="button"
          className="mac-segmented-item"
          disabled={disabled}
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
        <div className="mac-section-heading flex items-center justify-between gap-2 px-1">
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

/**
 * The field that filters a list, drawn like the Mac's sidebar and inspector filter field: a 28 px
 * capsule in the control fill with a filter glyph, a plain text field, a clear button while there
 * is text, and an optional `accessory` (a `MacSelect` with `variant="popup"`, or a small icon
 * button) inside its trailing end. Escape clears the text and leaves the field.
 */
export function MacFilterField({
  id,
  value,
  placeholder = 'Filter',
  ariaLabel,
  onChange,
  inputRef,
  accessory,
  className = '',
}: {
  id?: string;
  value: string;
  placeholder?: string;
  ariaLabel: string;
  onChange: (value: string) => void;
  inputRef?: Ref<HTMLInputElement>;
  accessory?: ReactNode;
  className?: string;
}) {
  return (
    <div
      className={`mac-filter-field flex flex-1 items-center gap-1.5 min-w-0 h-[28px] pointer-coarse:h-[36px] pl-2.5 ${accessory ? 'pr-1' : 'pr-2'} rounded-full border border-card-border bg-control focus-within:border-accent focus-within:ring-2 focus-within:ring-accent/30 transition-colors ${className}`.trim()}
    >
      <ListFilter className="w-3.5 h-3.5 flex-none text-secondary" strokeWidth={1.9} aria-hidden />
      <input
        ref={inputRef}
        id={id}
        type="search"
        value={value}
        placeholder={placeholder}
        aria-label={ariaLabel}
        spellCheck={false}
        autoComplete="off"
        onChange={(event) => onChange(event.target.value)}
        onKeyDown={(event) => {
          if (event.key === 'Escape') {
            onChange('');
            event.currentTarget.blur();
          }
        }}
        className="flex-1 min-w-0 bg-transparent border-0 outline-none text-[12px] text-primary placeholder:text-secondary [&::-webkit-search-cancel-button]:hidden"
      />
      {value && (
        <button
          type="button"
          aria-label="Clear Filter"
          title="Clear the filter"
          onClick={() => onChange('')}
          className="flex items-center justify-center flex-none w-4 h-4 rounded-full bg-pressed text-secondary hover:text-primary transition-colors"
        >
          <X className="w-2.5 h-2.5" strokeWidth={2.4} aria-hidden />
        </button>
      )}
      {accessory}
    </div>
  );
}
