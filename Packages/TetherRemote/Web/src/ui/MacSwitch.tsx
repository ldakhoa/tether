// macOS-style pill toggle switch built on Base UI Switch.

import { Switch } from '@base-ui/react/switch';

interface MacSwitchProps {
  id?: string;
  checked: boolean;
  disabled?: boolean;
  ariaLabel?: string;
  onCheckedChange: (checked: boolean) => void;
}

export function MacSwitch({ id, checked, disabled, ariaLabel, onCheckedChange }: MacSwitchProps) {
  return (
    <Switch.Root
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
