// Switches in a glass scene use the library’s drag and keyboard behavior.

import { GlassSwitch, useHasGlassScene } from '@moerat/liquid-glass/react';
import { Switch } from '@base-ui/react/switch';
import { useRef } from 'react';

interface MacSwitchProps {
  id?: string;
  ref?: (control: HTMLElement | null) => void;
  checked: boolean;
  disabled?: boolean;
  ariaLabel?: string;
  onCheckedChange: (checked: boolean) => void;
}

export function MacSwitch({ id, ref, checked, disabled, ariaLabel, onCheckedChange }: MacSwitchProps) {
  const cancelled = useRef(false);
  if (useHasGlassScene()) {
    return (
      <GlassSwitch
        ref={ref}
        id={id}
        aria-label={ariaLabel}
        checked={checked}
        disabled={disabled}
        onPointerDown={() => { cancelled.current = false; }}
        onPointerCancel={() => { cancelled.current = true; }}
        onPointerUp={event => {
          // A vertical drag out of the row should not send a device setting.
          const rect = event.currentTarget.getBoundingClientRect();
          cancelled.current ||= event.clientY < rect.top - 12 || event.clientY > rect.bottom + 12;
        }}
        onClick={event => { if (!event.detail) cancelled.current = false; }}
        onCheckedChange={next => {
          if (!cancelled.current && next !== checked) onCheckedChange(next);
        }}
      />
    );
  }
  return (
    <Switch.Root
      ref={ref}
      id={id}
      checked={checked}
      disabled={disabled}
      aria-label={ariaLabel}
      onCheckedChange={(next) => onCheckedChange(next)}
      className="mac-switch"
    >
      <Switch.Thumb className="mac-switch-thumb" />
    </Switch.Root>
  );
}
