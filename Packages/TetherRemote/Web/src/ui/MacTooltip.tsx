// Crisp floating tooltip with optional keyboard shortcut hint built on Base UI Tooltip.

import { Tooltip } from '@base-ui/react/tooltip';
import type { ReactElement, ReactNode } from 'react';

export function MacTooltipProvider({ children }: { children: ReactNode }) {
  return (
    <Tooltip.Provider delay={420} closeDelay={0}>
      {children}
    </Tooltip.Provider>
  );
}

interface MacTooltipProps {
  label: string;
  shortcut?: string;
  side?: 'top' | 'bottom' | 'left' | 'right';
  /** For a label that is a sentence or two: it breaks into lines. */
  wrap?: boolean;
  children: ReactElement;
}

export function MacTooltip({ label, shortcut, side = 'bottom', wrap, children }: MacTooltipProps) {
  if (!label) return children;
  return (
    <Tooltip.Root>
      <Tooltip.Trigger render={children} />
      <Tooltip.Portal>
        <Tooltip.Positioner side={side} sideOffset={7} className="z-50 pointer-events-none">
          <Tooltip.Popup className={`mac-tooltip flex items-center gap-1.5 px-2 py-1 text-[11px] font-medium ${wrap ? 'max-w-[260px] whitespace-normal' : 'whitespace-nowrap'}`}>
            <span>{label}</span>
            {shortcut && (
              <kbd className="px-1 py-px rounded bg-white/14 text-[10px] font-sans opacity-85">
                {shortcut}
              </kbd>
            )}
          </Tooltip.Popup>
        </Tooltip.Positioner>
      </Tooltip.Portal>
    </Tooltip.Root>
  );
}
