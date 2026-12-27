import { Eye, EyeOff, ListChecks, Star, StarOff, X } from 'lucide-react';
import { useLayoutEffect, useRef, useState } from 'react';
import { Button } from './components/ui/button.tsx';
import { Tooltip } from './components/ui/tooltip.tsx';
import { deviceRange } from './deviceRange.ts';
import type { DeviceRow, FleetView } from './dashboard.ts';

type VisibilityChange = {
  hidden: boolean;
  devices: Pick<DeviceRow, 'key' | 'name' | 'host'>[];
};

function ConfirmVisibility({ change, selected, pending, cancel, confirm }: {
  change: VisibilityChange; selected: DeviceRow[]; pending: boolean;
  cancel: () => void; confirm: () => void;
}) {
  const dialog = useRef<HTMLDialogElement>(null);
  const { hidden, devices } = change;
  const targets = new Map(selected.filter(row => !!row.hidden !== hidden).map(row => [row.key, row]));
  const stale = targets.size !== devices.length || devices.some(row => {
    const live = targets.get(row.key);
    return !live || live.name !== row.name || live.host !== row.host;
  });
  useLayoutEffect(() => {
    const sheet = dialog.current!;
    sheet.showModal();
    return () => sheet.close();
  }, []);
  const action = hidden ? 'Hide' : 'Show';
  return <dialog ref={dialog} aria-labelledby="visibility-title" aria-describedby="visibility-note"
    className="w-[min(420px,92vw)] space-y-3 border border-border p-5 text-foreground"
    onCancel={event => { event.preventDefault(); if (!pending) cancel(); }}>
    <h2 id="visibility-title" className="font-semibold">{action} {devices.length} {devices.length === 1 ? 'device' : 'devices'}?</h2>
    <p id="visibility-note" className="text-secondary">{hidden
      ? 'These devices will disappear from the team’s default list. Access and active sessions won’t change.'
      : 'These devices will reappear in the team’s default list.'}</p>
    <ul className="max-h-[40dvh] divide-y divide-separator overflow-auto" tabIndex={0} aria-label="Affected devices">
      {devices.map(row => <li className="flex justify-between gap-3 py-2 wrap-anywhere" key={row.key}>
        <span className="font-medium">{row.name}</span><span className="text-right text-secondary">{row.host}</span>
      </li>)}
    </ul>
    {stale && !pending && <p role="alert" className="text-error">The device list changed. Cancel and review your selection.</p>}
    <div className="flex justify-end gap-2">
      <Button variant="outline" disabled={pending} onClick={cancel}>Cancel</Button>
      <Button hub disabled={pending || stale} onClick={confirm}>{pending ? 'Saving…' : action}</Button>
    </div>
  </dialog>;
}

export function useDeviceSelection(fleet: FleetView) {
  const [selection, select] = useState<Set<string> | null>(null);
  const [pending, setPending] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [change, setChange] = useState<VisibilityChange | null>(null);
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
    if (!views?.setHidden || !selection) setChange(null);
    if (!selection) return;
    if (!views) select(null);
    else if (selected.length !== selection.size) select(new Set(selected.map(device => device.key)));
  }, [views, selection, selected]);

  function close() {
    setChange(null);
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

  function visibilityAction(hidden: boolean) {
    if (!views?.setHidden) return null;
    const affected = selected.filter(device => !!device.hidden !== hidden);
    if (!affected.length) return null;
    const Icon = hidden ? EyeOff : Eye;
    const label = hidden ? 'Hide…' : 'Show…';
    return <Tooltip label={label} side="top"><Button hub size="sm" variant="ghost" aria-label={label}
      className="max-sm:size-8 max-sm:p-0" aria-haspopup="dialog" disabled={pending}
      onClick={() => {
        setError(null);
        setChange({ hidden, devices: affected.map(({ key, name, host }) => ({ key, name, host })) });
      }}>
      <Icon size={15} aria-hidden /><span className="max-sm:hidden">{label}</span>
    </Button></Tooltip>;
  }

  async function save(edit: { favorite: boolean } | VisibilityChange) {
    if (!views || pending || !selected.length) return;
    setPending(true);
    setError(null);
    try {
      const message = 'favorite' in edit
        ? await views.setFavorites(selected.map(device => device.key), edit.favorite)
        : views.setHidden ? await views.setHidden(edit.devices.map(device => device.key), edit.hidden)
          : 'Your permissions changed. Refresh the page.';
      setChange(null);
      if (message) setError(message);
      else close();
    } finally {
      setPending(false);
    }
  }

  return {
    checkbox,
    trigger: views && (selection || fleet.groups.length > 0) && <Button ref={trigger} size="sm" variant="outline" className="device-tool"
      aria-label="Select devices" aria-pressed={!!selection} disabled={pending}
      onClick={() => selection ? close() : select(new Set())}>
      <ListChecks size={15} aria-hidden /><span>{selection ? 'Done' : 'Select'}</span>
    </Button>,
    bar: selection && <div role="group" aria-label="Selected devices" aria-busy={pending}
      className="fleet-bottom-action sticky bottom-3 z-[5] mx-auto flex max-w-full flex-wrap items-center justify-center gap-1 rounded-xl border border-border bg-popover p-1.5 text-xs shadow-lg sm:p-2">
      <div className="flex items-center gap-1 sm:pr-2">
        {checkbox(devices, 'Select all matching devices')}
        <span role="status" className="tabular-nums">{pending ? 'Saving…' : `${selected.length} selected`}</span>
      </div>
      {!pending && selected.length === 1 && <span className="hidden pr-2 text-muted-foreground xl:inline">Shift-click to select a range</span>}
      <Tooltip label="Favorite" side="top"><Button hub size="sm" variant="ghost" aria-label="Favorite" className="max-sm:size-8 max-sm:p-0"
        disabled={pending || !selected.some(device => !device.favorite)} onClick={() => save({ favorite: true })}>
        <Star size={15} aria-hidden /><span className="max-sm:hidden">Favorite</span>
      </Button></Tooltip>
      <Tooltip label="Unfavorite" side="top"><Button hub size="sm" variant="ghost" aria-label="Unfavorite" className="max-sm:size-8 max-sm:p-0"
        disabled={pending || !selected.some(device => device.favorite)} onClick={() => save({ favorite: false })}>
        <StarOff size={15} aria-hidden /><span className="max-sm:hidden">Unfavorite</span>
      </Button></Tooltip>
      {visibilityAction(true)}
      {visibilityAction(false)}
      {change && views?.setHidden && <ConfirmVisibility change={change} selected={selected} pending={pending}
        cancel={() => setChange(null)} confirm={() => save(change)} />}
      <Button size="icon-sm" variant="ghost" disabled={pending} aria-label="Cancel selection" onClick={close}><X size={14} aria-hidden /></Button>
      {error && <p role="alert" className="basis-full px-2 pt-1 text-error wrap-anywhere">{error}</p>}
    </div>,
  };
}
