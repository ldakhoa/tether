import { Menu } from '@base-ui/react/menu';
import type { ReactNode } from 'react';

export const DropdownMenu = Menu.Root;
export const DropdownMenuTrigger = Menu.Trigger;

export function DropdownMenuContent({ children, side = 'bottom', align = 'end' }: {
  children: ReactNode; side?: 'top' | 'bottom'; align?: 'start' | 'end';
}) {
  return <Menu.Portal>
    <Menu.Positioner side={side} align={align} sideOffset={6} className="z-50 outline-none">
      <Menu.Popup data-slot="dropdown-menu-content" className="max-h-[var(--available-height)] w-52 max-w-[90vw] overflow-y-auto rounded-xl border border-input bg-popover p-1 text-popover-foreground shadow-lg outline-none">
        {children}
      </Menu.Popup>
    </Menu.Positioner>
  </Menu.Portal>;
}

export function DropdownMenuItem(props: Menu.Item.Props) {
  return <Menu.Item data-slot="dropdown-menu-item" className="flex cursor-default items-center gap-2 rounded-lg px-2 py-1.5 text-[13px] outline-none select-none data-highlighted:bg-accent data-disabled:opacity-50" {...props} />;
}
