import { Button as ButtonPrimitive } from '@base-ui/react/button';
import { cva, type VariantProps } from 'class-variance-authority';
import { cn } from '@fleet/lib/utils';
import { hubControlHints, useHubReachable } from '../../hubHooks.ts';

export const buttonVariants = cva(
  'fleet-button inline-flex shrink-0 items-center justify-center gap-1.5 border text-xs font-medium whitespace-nowrap no-underline outline-none transition-colors focus-visible:ring-2 focus-visible:ring-ring disabled:pointer-events-none disabled:opacity-45 aria-disabled:cursor-not-allowed aria-disabled:opacity-45 [&_svg]:shrink-0',
  {
    variants: {
      variant: {
        tab: 'fleet-tab rounded-full border-transparent',
        default: 'rounded-full border-transparent bg-primary text-primary-foreground shadow-xs hover:bg-primary-hover',
        outline: 'rounded-full border-border bg-muted text-foreground shadow-xs hover:bg-accent',
        ghost: 'rounded-lg border-transparent text-muted-foreground hover:bg-accent hover:text-foreground aria-expanded:bg-accent',
        link: 'rounded-lg border-transparent text-foreground hover:underline underline-offset-4',
      },
      size: {
        default: 'h-7 px-2.5',
        sm: 'h-7 px-2.5',
        icon: 'size-7 rounded-lg',
        'icon-sm': 'size-7 rounded-lg',
      },
    },
    compoundVariants: [
      { variant: 'outline', size: ['icon', 'icon-sm'], className: 'border-transparent bg-transparent text-muted-foreground shadow-none hover:bg-accent hover:text-foreground' },
    ],
    defaultVariants: { variant: 'default', size: 'default' },
  },
);

/**
 * `hub` marks a button whose action goes to the hub: it is off, with the reason, while the hub is
 * not answering, instead of failing when pressed.
 */
export function Button({ className, variant, size, hub, disabled, title, ...props }: Omit<ButtonPrimitive.Props, 'className'> &
  VariantProps<typeof buttonVariants> & { className?: string; hub?: boolean }) {
  const reachable = useHubReachable();
  const hints = hubControlHints(hub, reachable, title);
  const off = hints.off;
  return <ButtonPrimitive type="button" data-slot="button" className={cn(buttonVariants({ variant, size }), className)}
    disabled={disabled || off} focusableWhenDisabled={off || props.focusableWhenDisabled} title={hints.title} {...props} />;
}
