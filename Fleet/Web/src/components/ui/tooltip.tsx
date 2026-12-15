import { Tooltip as TooltipPrimitive } from '@base-ui/react/tooltip';
import type { ReactElement, ReactNode } from 'react';

export const TooltipProvider = TooltipPrimitive.Provider;

export function Tooltip({ children, label, side = 'bottom' }: {
  children: ReactElement; label: ReactNode; side?: 'top' | 'right' | 'bottom' | 'left';
}) {
  return <TooltipPrimitive.Root>
    <TooltipPrimitive.Trigger render={children} />
    <TooltipPrimitive.Portal>
      <TooltipPrimitive.Positioner side={side} sideOffset={6} className="pointer-events-none z-50">
        <TooltipPrimitive.Popup data-slot="tooltip-content" className="flex max-w-xs items-center gap-2 rounded-md bg-foreground px-2 py-1 text-xs text-background shadow-md">
          {label}
        </TooltipPrimitive.Popup>
      </TooltipPrimitive.Positioner>
    </TooltipPrimitive.Portal>
  </TooltipPrimitive.Root>;
}
