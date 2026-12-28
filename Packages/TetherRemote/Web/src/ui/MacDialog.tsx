// Shared parts of the browser's modal sheets. Keep the native dialog for focus
// containment, dismissal and restoring focus to the control that opened it.
import { DestructiveButton } from './MacControls.tsx';
import { type LucideIcon, Loader2 } from 'lucide-react';
import { useEffect, useRef, type ReactNode } from 'react';

export function useModal(open: boolean) {
  const dialogRef = useRef<HTMLDialogElement>(null);
  useEffect(() => {
    const dialog = dialogRef.current;
    if (!dialog || dialog.open === open) return;
    if (open) dialog.showModal();
    else dialog.close();
  }, [open]);
  return dialogRef;
}

export function DialogHeader({ id, title, subtitle, subtitleId, icon }: {
  id: string;
  title: string;
  subtitle?: ReactNode;
  subtitleId?: string;
  icon?: ReactNode;
}) {
  return (
    <header className={`flex gap-3 ${subtitle ? 'items-start' : 'items-center'}`}>
      {icon}
      <div className="min-w-0 [overflow-wrap:anywhere]">
        <h2 id={id} className="text-[13px] font-semibold text-primary">{title}</h2>
        {subtitle && <p id={subtitleId} className="mt-1.5 text-[12px] text-secondary">{subtitle}</p>}
      </div>
    </header>
  );
}

export function DialogError({ message, id }: { message: string | null; id?: string }) {
  if (!message) return null;
  return (
    <p id={id} className="text-[12px] text-error [overflow-wrap:anywhere]" role="alert">
      {message}
    </p>
  );
}

export function DialogFooter({ action, ready, onClose, cancel = 'Cancel', busyLabel, cancelWhileBusy, destructiveIcon, leading }: {
  action: string;
  ready: boolean;
  onClose: () => void;
  cancel?: string;
  busyLabel?: string;
  cancelWhileBusy?: boolean;
  destructiveIcon?: LucideIcon;
  leading?: ReactNode;
}) {
  return (
    <footer className="dialog-actions">
      {leading}
      {busyLabel && (
        <span className="flex items-center gap-1.5 mr-auto text-[12px] text-secondary" role="status">
          <Loader2 className="size-3.5 animate-spin" aria-hidden />
          {busyLabel}
        </span>
      )}
      <button type="button" className="push-button" disabled={!!busyLabel && !cancelWhileBusy} onClick={onClose}>
        {cancel}
      </button>
      {destructiveIcon ? (
        <DestructiveButton type="submit" icon={destructiveIcon} disabled={!ready || !!busyLabel}>
          {action}
        </DestructiveButton>
      ) : (
        <button type="submit" className="push-button primary" disabled={!ready || !!busyLabel}>
          {action}
        </button>
      )}
    </footer>
  );
}
