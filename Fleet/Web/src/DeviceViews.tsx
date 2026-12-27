import { Bookmark, Check, ChevronDown, Pencil, Plus, Trash2 } from 'lucide-react';
import { useEffect, useLayoutEffect, useRef, useState } from 'react';
import { Button } from './components/ui/button.tsx';
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuTrigger } from './components/ui/dropdown-menu.tsx';
import { Input } from './components/ui/input.tsx';
import { Choice } from './Filters.tsx';
import { CopyLink } from './CopyLink.tsx';
import { hasDeviceFilters, type DeviceFilters, type DeviceViews, type FleetView } from './dashboard.ts';

type Draft = { filters: DeviceFilters; original?: DeviceViews['items'][number] };

function Editor({ views, draft, close }: { views: DeviceViews; draft: Draft; close: () => void }) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [replace, setReplace] = useState(draft.original?.id ?? '');
  const [name, setName] = useState(draft.original?.name ?? '');
  const [remove, setRemove] = useState(false);
  const [pending, setPending] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const original = views.items.find(item => item.id === replace);
  const stale = !!replace && !original;
  useLayoutEffect(() => {
    const sheet = dialog.current!;
    sheet.showModal();
    sheet.querySelector('input')?.select();
    return () => sheet.close();
  }, []);
  async function submit() {
    if (pending || stale || (!remove && !name.trim())) return;
    setPending(true);
    const problem = await views.change(remove ? { action: 'delete_device_view', id: replace }
      : { action: 'save_device_view', name: name.trim(), filters: draft.filters, replace: replace || undefined });
    if (!problem) return close();
    setError(problem);
    setPending(false);
  }
  const title = remove ? 'Delete saved view?' : replace ? 'Update device view' : 'Save device view';
  return <dialog ref={dialog} aria-labelledby="device-view-title" className="w-[min(420px,92vw)] border border-border p-5 text-foreground wrap-anywhere"
    onCancel={event => { event.preventDefault(); if (!pending) close(); }}>
    <form className="space-y-4" onSubmit={event => { event.preventDefault(); void submit(); }}>
      <h2 className="font-semibold" id="device-view-title">{title}</h2>
      {remove ? <p>Remove “{original?.name ?? name}” from your account? Your current filters will stay in place.</p> : <>
        {!!views.items.length && <label className="flex items-center justify-between gap-3 text-xs text-secondary">Save as
          <Choice ariaLabel="Save as" value={replace} className="max-w-[68%]" disabled={pending}
            options={[{ value: '', label: 'New view' }, ...views.items.map(item => ({ value: item.id, label: item.name }))]}
            onValueChange={id => {
              setReplace(id);
              setName(views.items.find(item => item.id === id)?.name ?? '');
              setError(null);
            }} />
        </label>}
        <label className="block text-xs text-secondary">View name
          <Input value={name} className="mt-1.5" required maxLength={60} disabled={pending} autoComplete="off"
            placeholder="Free test phones" onChange={event => { setName(event.target.value); setError(null); }} />
        </label>
        <p className="text-xs text-secondary">{replace ? 'Replace this view with the current filters and grouping.' : 'Save the current filters and grouping to your account.'} Show hidden stays off when opening a view.</p>
      </>}
      {!pending && (error || stale) && <p role="alert" className="text-xs text-error">{stale ? 'This view changed. Reopen it to try again.' : error}</p>}
      <div className="flex flex-wrap items-center justify-end gap-2">
        {!remove && original && <Button variant="ghost" size="icon" className="mr-auto text-error" aria-label="Delete view"
          disabled={pending} onClick={() => { setRemove(true); setError(null); dialog.current?.querySelector<HTMLButtonElement>('[data-cancel]')?.focus(); }}>
          <Trash2 size={14} aria-hidden />
        </Button>}
        <Button data-cancel="" variant="outline" disabled={pending} onClick={close}>Cancel</Button>
        <Button type="submit" variant={remove ? 'destructive' : undefined}
          disabled={pending || stale || (!remove && !name.trim())}>
          {remove ? 'Delete view' : replace ? 'Update view' : 'Save view'}
        </Button>
      </div>
    </form>
  </dialog>;
}

export function ViewMenu({ fleet, views }: { fleet: FleetView; views: DeviceViews }) {
  const [draft, setDraft] = useState<Draft | null>(null);
  const trigger = useRef<HTMLButtonElement>(null);
  const restore = useRef(false);
  const active = views.items.find(item => item.active);
  const filters = fleet.finding;
  useLayoutEffect(() => {
    if (!draft && restore.current) trigger.current?.focus();
    restore.current = !!draft;
  }, [draft]);
  useEffect(() => {
    function shortcut(event: KeyboardEvent) {
      if (event.defaultPrevented || event.isComposing || !event.altKey || event.shiftKey || event.metaKey || event.ctrlKey
        || event.code !== 'KeyV' || document.querySelector('dialog[open], [role="menu"], [role="dialog"]')
        || (event.target instanceof Element && event.target.closest('input, textarea, select, [contenteditable]'))) return;
      event.preventDefault();
      if (!event.repeat) setDraft({ filters, original: active });
    }
    addEventListener('keydown', shortcut);
    return () => removeEventListener('keydown', shortcut);
  }, [filters, active]);
  return <>
    <DropdownMenu modal={false}>
      <DropdownMenuTrigger render={<Button ref={trigger} variant="outline" className={active ? undefined : 'device-tool'} aria-keyshortcuts="Alt+V" aria-label={active ? `Device views: ${active.name}` : 'Device views'} />}>
        <Bookmark size={14} aria-hidden /><span className="max-w-32 truncate">{active?.name ?? 'Views'}</span><ChevronDown size={12} aria-hidden />
      </DropdownMenuTrigger>
      <DropdownMenuContent>
        <DropdownMenuItem onClick={() => fleet.find({ words: '', version: '' }, false)}>All devices</DropdownMenuItem>
        {views.items.map(item => <DropdownMenuItem key={item.id} onClick={item.open}>
          <span className="truncate" title={item.name}>{item.name}</span>
          {item.active && <Check size={14} aria-label="Current view" className="ml-auto shrink-0" />}
        </DropdownMenuItem>)}
        <div role="separator" className="my-1 border-t border-border" />
        <DropdownMenuItem onClick={() => setDraft({ filters, original: active })}>
          {active ? <><Pencil size={14} aria-hidden />Edit view…</> : <><Plus size={14} aria-hidden />Save view…</>}
          <kbd className="ml-auto text-xs text-secondary">Alt V</kbd>
        </DropdownMenuItem>
      </DropdownMenuContent>
    </DropdownMenu>
    {(active || filters.group || hasDeviceFilters(filters)) &&
      <CopyLink key={views.link} url={views.link} name={active?.name ?? 'device filters'} kind="view" />}
    {draft && <Editor draft={draft} views={views} close={() => setDraft(null)} />}
  </>;
}
