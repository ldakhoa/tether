import type { ComponentProps } from 'react';
import { cn } from '@fleet/lib/utils';

export function Input({ className, type, ...props }: ComponentProps<'input'>) {
  return <input type={type} data-slot="input" className={cn(
    'flex h-8 w-full min-w-0 rounded-md border border-input bg-card px-2.5 text-[13px] text-foreground shadow-xs outline-none placeholder:text-muted-foreground focus-visible:border-ring focus-visible:ring-2 focus-visible:ring-ring/25 disabled:opacity-50',
    className,
  )} {...props} />;
}
