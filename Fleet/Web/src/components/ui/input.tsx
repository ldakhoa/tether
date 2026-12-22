import type { ComponentProps } from 'react';
import { cn } from '@fleet/lib/utils';

export function Input({ className, type, ...props }: ComponentProps<'input'>) {
  return <input type={type} data-slot="input" className={cn(
    'flex h-8 w-full min-w-0 rounded-(--radius-control) border border-input bg-card px-2.5 text-[13px] text-foreground outline-none placeholder:text-muted-foreground disabled:opacity-50',
    className,
  )} {...props} />;
}
