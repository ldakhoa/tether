import { MacSwitch } from '../ui/MacSwitch.tsx';
import { Icon } from './Icon.tsx';

export function InfoRow({ label, value, mono = false, action }: {
  label: string;
  value: string;
  mono?: boolean;
  action?: React.ReactNode;
}) {
  return (
    <div className="flex items-baseline justify-between gap-3 py-2 px-3">
      <span className="text-[12px] text-primary flex-none">{label}</span>
      <div className="flex items-center justify-end gap-1.5 min-w-0">
        <span
          className={`text-right text-secondary select-text ${mono ? 'break-all font-mono text-[10.5px]' : 'break-words text-[12px] tabular-nums'}`}
        >
          {value}
        </span>
        {action}
      </div>
    </div>
  );
}

export function SettingLabel({ icon, label }: { icon: string; label: string }) {
  return (
    <span className="inline-flex items-center gap-2 min-w-0" data-lg-ignore="">
      <Icon name={icon} className="icon w-[15px] h-[15px] text-secondary" />
      <span className="text-[12px] text-primary truncate">{label}</span>
    </span>
  );
}

export function SettingSwitch({ icon, label, value, busy, onApply }: {
  icon: string;
  label: string;
  value: boolean;
  busy: boolean;
  onApply: (value: boolean) => void;
}) {
  return (
    <div className="flex items-center justify-between gap-2 min-h-[35px] py-1">
      <SettingLabel icon={icon} label={label} />
      <MacSwitch
        ariaLabel={label}
        checked={value}
        disabled={busy}
        onCheckedChange={onApply}
      />
    </div>
  );
}
