import type { ComponentProps } from 'react';
import { cn } from '@fleet/lib/utils';

export function Badge({ className, ...props }: ComponentProps<'span'>) {
  return <span data-slot="badge" className={cn(
    'inline-flex shrink-0 items-center gap-1.5 rounded-md border border-border px-1.5 py-0.5 text-xs font-medium whitespace-nowrap text-muted-foreground',
    className,
  )} {...props} />;
}
