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
        default: 'fleet-pill rounded-full text-primary-foreground before:border-transparent before:bg-primary hover:before:bg-primary-hover',
        destructive: 'fleet-pill rounded-full text-white before:border-transparent before:bg-destructive hover:before:bg-destructive/90',
        outline: 'rounded-full text-foreground',
        ghost: 'rounded-lg border-transparent text-muted-foreground hover:bg-accent hover:text-foreground aria-expanded:bg-accent',
        link: 'rounded-lg border-transparent text-foreground hover:underline underline-offset-4',
      },
      size: {
        default: 'h-(--control-height) px-3',
        sm: 'h-(--control-height) px-3',
        icon: 'fleet-icon size-(--control-height) rounded-lg',
        'icon-sm': 'fleet-icon size-(--control-height) rounded-lg',
      },
    },
    compoundVariants: [
      { variant: 'outline', size: ['default', 'sm'], className: 'fleet-pill before:border-border before:bg-muted hover:before:bg-accent' },
      { variant: 'outline', size: ['icon', 'icon-sm'], className: 'border-transparent text-muted-foreground hover:bg-accent hover:text-foreground' },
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
