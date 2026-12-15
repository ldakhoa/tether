import { ChevronDown } from 'lucide-react';
import type { ComponentProps } from 'react';
import { cn } from '@fleet/lib/utils';

export function NativeSelect({ className, ...props }: ComponentProps<'select'>) {
  return <div data-slot="native-select-wrapper" className={cn('relative min-w-0 max-w-full', className)}>
    <select data-slot="native-select" className="h-8 w-full appearance-none truncate rounded-md border border-input bg-card pr-7 pl-2.5 text-xs font-medium text-foreground shadow-xs outline-none focus-visible:border-ring focus-visible:ring-2 focus-visible:ring-ring/25 disabled:opacity-50" {...props} />
    <ChevronDown className="pointer-events-none absolute top-1/2 right-2 size-3.5 -translate-y-1/2 text-muted-foreground" aria-hidden />
  </div>;
}
