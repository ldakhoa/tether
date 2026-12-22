import { Tooltip } from '@base-ui/react/tooltip';
import { createContext, useContext, useMemo, useState } from 'react';
import type { ReactElement, ReactNode } from 'react';

export function MacTooltipProvider({ children }: { children: ReactNode }) {
  return (
    <Tooltip.Provider delay={420} closeDelay={0}>
      {children}
    </Tooltip.Provider>
  );
}

interface Hint {
  label: string;
  shortcut?: string;
  side?: 'top' | 'bottom' | 'left' | 'right';
  wrap?: boolean;
}

const Group = createContext<Tooltip.Handle<Hint> | null>(null);

function Label({ label, shortcut, wrap }: Hint) {
  return (
    <div className={`flex items-center gap-1.5 px-2 py-1 ${wrap ? 'max-w-[260px] whitespace-normal' : 'whitespace-nowrap'}`}>
      <span>{label}</span>
      {shortcut && <kbd className="px-1 py-px rounded bg-white/14 text-[10px] font-sans opacity-85">{shortcut}</kbd>}
    </div>
  );
}

/** Keep one floating label across all the capsules in a toolbar. */
export function MacTooltipGroup({ children, disabled }: { children: ReactNode; disabled?: boolean }) {
  const [handle] = useState(() => Tooltip.createHandle<Hint>());
  return (
    <Group.Provider value={handle}>
      {children}
      <Tooltip.Root handle={handle} disabled={disabled} disableHoverablePopup>
        {({ payload }) => (
          <Tooltip.Portal>
            <Tooltip.Positioner side={payload?.side ?? 'bottom'} sideOffset={8} className="mac-tool-tip z-50 pointer-events-none">
              <Tooltip.Popup className="mac-tooltip overflow-hidden text-[11px] font-medium">
                <Tooltip.Viewport className="relative">
                  {payload && <Label {...payload} />}
                </Tooltip.Viewport>
              </Tooltip.Popup>
            </Tooltip.Positioner>
          </Tooltip.Portal>
        )}
      </Tooltip.Root>
    </Group.Provider>
  );
}

export function MacTooltip({ label, shortcut, side = 'bottom', wrap, children }: Hint & { children: ReactElement }) {
  const group = useContext(Group);
  const hint = useMemo(() => ({ label, shortcut, side, wrap }), [label, shortcut, side, wrap]);
  if (!label) return children;
  if (group) return <Tooltip.Trigger handle={group} payload={hint} delay={220} closeDelay={90} render={children} />;
  return (
    <Tooltip.Root>
      <Tooltip.Trigger render={children} />
      <Tooltip.Portal>
        <Tooltip.Positioner side={side} sideOffset={7} className="z-50 pointer-events-none">
          <Tooltip.Popup className="mac-tooltip text-[11px] font-medium">
            <Label {...hint} />
          </Tooltip.Popup>
        </Tooltip.Positioner>
      </Tooltip.Portal>
    </Tooltip.Root>
  );
}
