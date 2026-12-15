import { ListChecks, Star, StarOff, X } from 'lucide-react';
import { useLayoutEffect, useRef, useState } from 'react';
import { Button } from './components/ui/button.tsx';
import { deviceRange } from './deviceRange.ts';
import type { DeviceRow, FleetView } from './dashboard.ts';

export function useDeviceSelection(fleet: FleetView) {
  const [selection, select] = useState<Set<string> | null>(null);
  const [pending, setPending] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const trigger = useRef<HTMLButtonElement>(null);
  const anchor = useRef<HTMLInputElement | null>(null);
  const restore = useRef(false);
  const views = fleet.deviceViews;
  const devices = selection ? fleet.groups.flatMap(group => group.entries) : [];
  const selected = devices.filter(device => selection?.has(device.key));
  useLayoutEffect(() => {
    if (!selection && restore.current) {
      restore.current = false;
      (trigger.current ?? document.querySelector<HTMLInputElement>('#fleet-overview input[type=search]'))?.focus();
    }
    if (!selection) return;
    if (!views) select(null);
    else if (selected.length !== selection.size) select(new Set(selected.map(device => device.key)));
  }, [views, selection, selected]);

  function close() {
    anchor.current = null;
    restore.current = true;
    select(null);
    setError(null);
  }

  function checkbox(entries: DeviceRow[], label: string, row = false) {
    if (!selection) return null;
    const count = entries.filter(entry => selection.has(entry.key)).length;
    return <label className={`inline-flex size-6 shrink-0 cursor-pointer items-center justify-center ${row ? 'after:absolute after:inset-0' : ''}`}>
      <input type="checkbox" data-device-key={row ? entries[0].key : undefined} aria-label={label} checked={count > 0 && count === entries.length}
        ref={input => { if (input) input.indeterminate = count > 0 && count < entries.length; }}
        data-list-item={row ? 'main' : undefined} data-list-key={row ? `select:${entries[0].key}` : undefined}
        className="size-4 cursor-pointer accent-primary" disabled={pending || !entries.length}
        onKeyDown={event => {
          if (event.key !== 'Escape' || event.defaultPrevented) return;
          event.preventDefault();
          close();
        }}
        onChange={event => {
          const next = new Set(selection);
          const input = event.currentTarget;
          let keys = entries.map(entry => entry.key);
          const previous = anchor.current;
          if (row && previous?.isConnected && !previous.closest('details:not([open])')
            && event.nativeEvent instanceof MouseEvent && event.nativeEvent.shiftKey) {
            const rows = input.closest('#fleet-overview')?.querySelectorAll<HTMLInputElement>('input[data-device-key]');
            const visible = Array.from(rows ?? []).filter(item => !item.closest('details:not([open])'));
            keys = deviceRange(visible.map(item => item.dataset.deviceKey!), previous.dataset.deviceKey!, keys[0]);
          } else {
            anchor.current = row ? input : null;
          }
          for (const key of keys) {
            if (input.checked) next.add(key);
            else next.delete(key);
          }
          select(next);
          setError(null);
        }} />
    </label>;
  }

  async function save(enabled: boolean) {
    if (!views || pending || !selected.length) return;
    setPending(true);
    setError(null);
    try {
      const message = await views.setFavorites(selected.map(device => device.key), enabled);
      if (message) setError(message);
      else close();
    } finally {
      setPending(false);
    }
  }

  return {
    checkbox,
    trigger: views && (selection || fleet.groups.length > 0) && <Button ref={trigger} size="sm" variant="outline"
      aria-label="Select devices" aria-pressed={!!selection} disabled={pending}
      onClick={() => selection ? close() : select(new Set())}>
      <ListChecks size={15} aria-hidden />{selection ? 'Done' : 'Select'}
    </Button>,
    bar: selection && <div role="group" aria-label="Selected devices" aria-busy={pending}
      className="sticky bottom-3 z-[5] mx-auto flex max-w-full flex-wrap items-center justify-center gap-1 rounded-xl border border-border bg-popover p-2 text-xs shadow-lg">
      <div className="flex items-center gap-1 pr-2">
        {checkbox(devices, 'Select all matching devices')}
        <span role="status" className="tabular-nums">{pending ? 'Saving…' : `${selected.length} selected`}</span>
      </div>
      {!pending && selected.length === 1 && <span className="hidden pr-2 text-muted-foreground lg:inline">Shift-click to select a range</span>}
      <Button size="sm" variant="ghost" className="max-sm:px-1.5" disabled={pending || !selected.some(device => !device.favorite)}
        onClick={() => save(true)}><Star size={14} aria-hidden className="max-sm:hidden" />Favorite</Button>
      <Button size="sm" variant="ghost" className="max-sm:px-1.5" disabled={pending || !selected.some(device => device.favorite)}
        onClick={() => save(false)}><StarOff size={14} aria-hidden className="max-sm:hidden" />Unfavorite</Button>
      <Button size="icon-sm" variant="ghost" disabled={pending} aria-label="Cancel selection" onClick={close}><X size={14} aria-hidden /></Button>
      {error && <p role="alert" className="basis-full px-2 pt-1 text-error wrap-anywhere">{error}</p>}
    </div>,
  };
}
