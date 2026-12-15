import { Switch as SwitchPrimitive } from '@base-ui/react/switch';
import { cn } from '@fleet/lib/utils';

export function Switch({ className, ...props }: Omit<SwitchPrimitive.Root.Props, 'className'> & { className?: string }) {
  return <SwitchPrimitive.Root data-slot="switch" className={cn(
    'group inline-flex h-4.5 w-8 shrink-0 items-center rounded-full border-2 border-transparent bg-muted-foreground/60 outline-none transition-colors focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-offset-2 disabled:opacity-50 data-checked:bg-primary',
    className,
  )} {...props}>
    <SwitchPrimitive.Thumb data-slot="switch-thumb" className="pointer-events-none block size-3.5 rounded-full bg-white shadow-sm transition-transform group-data-checked:translate-x-3.5" />
  </SwitchPrimitive.Root>;
}
