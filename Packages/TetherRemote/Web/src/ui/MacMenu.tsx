// macOS frosted-glass popover menu built on Base UI Menu.

import { MacTooltip } from './MacTooltip.tsx';
import { ContextMenu } from '@base-ui/react/context-menu';
import { Menu } from '@base-ui/react/menu';
import { Check } from 'lucide-react';
import type { ReactElement, ReactNode } from 'react';

export function MacMenu({
  trigger,
  tooltip,
  align = 'end',
  side = 'bottom',
  children,
}: {
  trigger: ReactElement;
  tooltip?: string;
  align?: 'start' | 'center' | 'end';
  side?: 'top' | 'bottom';
  children: ReactNode;
}) {
  return (
    <Menu.Root modal={false}>
      <MacTooltip label={tooltip ?? ''} side={side}><Menu.Trigger render={trigger} /></MacTooltip>
      <Menu.Portal>
        <Menu.Positioner align={align} side={side} sideOffset={6} className="z-50 outline-none">
          <Menu.Popup className="mac-popover min-w-[180px] max-w-[320px] max-h-[min(70vh,var(--available-height))] overflow-y-auto thin-scroll p-1 outline-none">
            {children}
          </Menu.Popup>
        </Menu.Positioner>
      </Menu.Portal>
    </Menu.Root>
  );
}

/**
 * The same popover opened by a secondary click (or a long press) on `trigger`. One menu can serve a
 * long list: `opensOn` is asked about the element under the press, and where it says no the browser
 * does what it would without a menu.
 */
export function MacContextMenu({
  trigger,
  opensOn,
  open,
  onOpenChange,
  children,
}: {
  trigger: ReactElement;
  opensOn?: (target: Element) => boolean;
  open?: boolean;
  onOpenChange?: (open: boolean) => void;
  children: ReactNode;
}) {
  return (
    <ContextMenu.Root open={open} onOpenChange={onOpenChange}>
      <ContextMenu.Trigger
        render={trigger}
        onContextMenu={(event) => {
          if (!opensOn || opensOn(event.target as Element)) return;
          event.preventBaseUIHandler();
          // The menu also listens on the document, to keep the browser's menu off its trigger.
          event.stopPropagation();
        }}
        onTouchStart={(event) => {
          if (opensOn && !opensOn(event.target as Element)) event.preventBaseUIHandler();
        }}
      />
      <ContextMenu.Portal>
        <ContextMenu.Positioner className="z-50 outline-none">
          <ContextMenu.Popup className="mac-popover min-w-[180px] max-w-[320px] p-1 outline-none">
            {children}
          </ContextMenu.Popup>
        </ContextMenu.Positioner>
      </ContextMenu.Portal>
    </ContextMenu.Root>
  );
}

export function MacMenuItem({
  icon,
  label,
  closeOnClick = true,
  shortcut,
  keyShortcuts,
  disabled,
  destructive,
  reason,
  onClick,
}: {
  icon?: ReactNode;
  label: string;
  closeOnClick?: boolean;
  shortcut?: string;
  keyShortcuts?: string;
  disabled?: boolean;
  /** Describes the command's current state or why it is disabled. */
  reason?: string;
  /** Erases something: drawn in the error colour, as a Mac menu draws a destructive item. */
  destructive?: boolean;
  onClick: () => void;
}) {
  return (
    <Menu.Item
      closeOnClick={closeOnClick}
      disabled={disabled}
      aria-keyshortcuts={keyShortcuts}
      title={reason}
      aria-description={reason}
      onClick={onClick}
      data-destructive={destructive ? '' : undefined}
      className={`flex items-center gap-2 min-h-[26px] px-2.5 rounded-[7px] text-[12px] ${destructive ? 'text-error' : 'text-primary'} select-none outline-none data-[highlighted]:bg-accent data-[highlighted]:text-on-accent data-[disabled]:opacity-40`}
    >
      {icon && <span className="flex-none opacity-80">{icon}</span>}
      <span className="flex-1 truncate">{label}</span>
      {shortcut && <span className="text-[11px] opacity-60 tabular-nums">{shortcut}</span>}
    </Menu.Item>
  );
}

/** A line of text at the top of a menu that says why some of its items are switched off. */
export function MacMenuNote({ children }: { children: ReactNode }) {
  return (
    <div role="note" className="max-w-[260px] px-2.5 pt-1 pb-1.5 text-[11px] leading-snug text-secondary select-none">
      {children}
    </div>
  );
}

export function MacMenuSeparator() {
  return <Menu.Separator className="h-px my-1 mx-2 bg-separator" />;
}

export function MacMenuCheckboxItem({
  label,
  checked,
  shortcut,
  closeOnClick,
  disabled,
  onCheckedChange,
}: {
  label: string;
  checked: boolean;
  shortcut?: string;
  closeOnClick?: boolean;
  disabled?: boolean;
  onCheckedChange: (checked: boolean) => void;
}) {
  return (
    <Menu.CheckboxItem
      checked={checked}
      closeOnClick={closeOnClick}
      disabled={disabled}
      onCheckedChange={onCheckedChange}
      className="flex items-center gap-2 min-h-[26px] px-2 rounded-[7px] text-[12px] text-primary select-none outline-none data-[highlighted]:bg-accent data-[highlighted]:text-on-accent data-[disabled]:opacity-40"
    >
      <span className="flex items-center justify-center w-3.5 h-3.5 flex-none">
        <Menu.CheckboxItemIndicator>
          <Check className="w-3.5 h-3.5" strokeWidth={2.2} aria-hidden />
        </Menu.CheckboxItemIndicator>
      </span>
      <span className="flex-1 truncate">{label}</span>
      {shortcut && <span aria-hidden className="text-[11px] opacity-60 tabular-nums">{shortcut}</span>}
    </Menu.CheckboxItem>
  );
}

export function MacMenuGroupLabel({ children }: { children: ReactNode }) {
  return (
    <Menu.GroupLabel className="px-2.5 pt-1 pb-0.5 text-[10.5px] font-semibold text-secondary select-none">
      {children}
    </Menu.GroupLabel>
  );
}

/** A section of a menu under a heading, like a SwiftUI menu's Section. */
export function MacMenuGroup({ label, children }: { label: string; children: ReactNode }) {
  return (
    <Menu.Group>
      <MacMenuGroupLabel>{label}</MacMenuGroupLabel>
      {children}
    </Menu.Group>
  );
}

export function MacMenuRadioGroup<T extends string>({
  label,
  value,
  options,
  onValueChange,
}: {
  label: string;
  value: T;
  options: readonly { value: T; label: string; icon?: ReactNode }[];
  onValueChange: (value: T) => void;
}) {
  return (
    <Menu.Group>
      <MacMenuGroupLabel>{label}</MacMenuGroupLabel>
      <Menu.RadioGroup value={value} onValueChange={(next) => onValueChange(next as T)}>
        {options.map((option) => (
          <Menu.RadioItem
            key={option.value}
            value={option.value}
            className="flex items-center gap-2 min-h-[26px] px-2 rounded-[7px] text-[12px] text-primary select-none outline-none data-[highlighted]:bg-accent data-[highlighted]:text-on-accent"
          >
            <span className="flex items-center justify-center w-3.5 h-3.5 flex-none">
              <Menu.RadioItemIndicator>
                <Check className="w-3.5 h-3.5" strokeWidth={2.2} aria-hidden />
              </Menu.RadioItemIndicator>
            </span>
            {option.icon && <span className="flex-none opacity-80">{option.icon}</span>}
            <span className="flex-1 truncate">{option.label}</span>
          </Menu.RadioItem>
        ))}
      </Menu.RadioGroup>
    </Menu.Group>
  );
}
