import { Keyboard, X } from 'lucide-react';
import { useEffect, useEffectEvent, useState } from 'react';
import { createPortal } from 'react-dom';
import { Button } from './components/ui/button.tsx';
import { Switch } from './components/ui/switch.tsx';
import type { Destination } from './dashboard.ts';
import { characterShortcut, navigationKeys } from './shortcuts.ts';
import { navigateList } from './listKeys.ts';

export function Keys({ keys }: { keys: string[] }) {
  return <span className="inline-flex shrink-0 items-center gap-1 text-xs text-muted-foreground">
    {keys.map(key => <kbd key={key} className="min-w-5 rounded border border-border bg-muted px-1 text-center font-sans leading-5">{key}</kbd>)}
  </span>;
}

function showDialog(popup: HTMLDialogElement | null) {
  if (!popup) return;
  popup.showModal();
  return () => popup.close();
}

export function ShortcutGuide({ search, links, workspace, open, show, close, enabled, toggle }: {
  search: () => void; links: Destination[]; workspace: boolean; open: boolean; show: () => void; close: () => void;
  enabled: boolean; toggle: (value: boolean) => void;
}) {
  const [pending, setPending] = useState(false);
  const pages = navigationKeys(links);
  const modifier = navigator.platform.startsWith('Mac') ? '⌘' : 'Ctrl';
  const action = useEffectEvent((event: KeyboardEvent, waiting: boolean) => {
    const target = event.target;
    if (!(target instanceof HTMLElement) || target.isContentEditable || target.closest('input, textarea, select, form, [role="textbox"], [role="combobox"], [role="searchbox"]')
      || document.querySelector('dialog[open], [role="menu"], [role="dialog"], [role="alertdialog"], [role="listbox"]:not(#workspace-results)')) return null;
    // Search the workspace from the page. Inside a dialog, keep its local search.
    if (event.key === '/' && !event.repeat && !event.isComposing && !event.defaultPrevented
      && !event.shiftKey && !event.altKey && !event.metaKey && !event.ctrlKey) {
      event.preventDefault();
      search();
      return null;
    }
    const result = characterShortcut(event, waiting, links);
    if (result) event.preventDefault();
    if (result === 'help') show();
    else if (result && result !== 'prefix') location.assign(result);
    return result;
  });
  useEffect(() => {
    let timer: number | undefined;
    const reset = () => {
      if (timer === undefined) return;
      clearTimeout(timer);
      timer = undefined;
      setPending(false);
    };
    const keydown = (event: KeyboardEvent) => {
      const waiting = timer !== undefined;
      reset();
      if (enabled && action(event, waiting) === 'prefix') {
        setPending(true);
        timer = window.setTimeout(reset, 1500);
      } else if (workspace && (enabled || event.key !== '/')) navigateList(event, enabled);
    };
    document.addEventListener('keydown', keydown);
    window.addEventListener('blur', reset);
    window.addEventListener('hashchange', reset);
    document.addEventListener('pointerdown', reset);
    document.addEventListener('focusin', reset);
    return () => {
      reset();
      document.removeEventListener('keydown', keydown);
      window.removeEventListener('blur', reset);
      window.removeEventListener('hashchange', reset);
      document.removeEventListener('pointerdown', reset);
      document.removeEventListener('focusin', reset);
    };
  }, [enabled, workspace]);
  if (pending && !open) return createPortal(<div role="status" className="fleet-bottom-action pointer-events-none fixed bottom-5 left-1/2 z-50 flex w-max max-w-[94vw] -translate-x-1/2 flex-wrap items-center justify-center gap-x-4 gap-y-2 rounded-xl border border-border bg-popover px-4 py-2.5 text-xs text-foreground shadow-lg">
    <span className="text-muted-foreground">Go to</span>
    {pages.map(page => <span className="inline-flex items-center gap-1.5" key={page.href}><Keys keys={[page.key.toUpperCase()]} />{page.label}</span>)}
  </div>, document.body);
  if (!open) return null;
  const groups: [string, [string, string[]][]][] = [
    ['General', [['Jump to', [modifier, 'K']], ['Toggle sidebar on desktop', [modifier, 'B']], ['Close dialog', ['Esc']]]],
  ];
  if (workspace) groups[0][1].push(['Find in the current view', [modifier, 'F']]);
  if (enabled) {
    groups[0][1].push(['Keyboard shortcuts', ['?']], ['Search Fleet', ['/']]);
    groups.push(['Go to · press in sequence', pages.map(page => [page.label, ['G', page.key.toUpperCase()]])]);
  }
  if (workspace) {
    const rows: [string, string[]][] = [['Move between results', ['↑', '↓']], ['First or last result', ['Home', 'End']], ['Open focused result', ['Enter']], ['Return to filter', ['Esc']]];
    if (enabled) rows.unshift(['Next or previous result', ['J', 'K']]);
    if (links.some(link => link.href === '#sessions')) {
      rows.push(['Return from session details', ['Esc']]);
      if (enabled) rows.push(['Next or previous session', ['J', 'K']]);
    }
    if (links.some(link => link.href === '/#runs')) {
      rows.push(['Preview a focused build or run', ['Space']]);
      rows.push(['Return from a run to results', ['Esc']]);
      rows.push(['View focused step in video', ['Enter']]);
      if (enabled) rows.push(['Next or previous failure or video step', ['J', 'K']]);
    }
    groups.push(['Lists', rows]);
  }
  return createPortal(<dialog ref={showDialog} aria-labelledby="shortcut-title" className="w-[min(500px,92vw)] border border-border p-0 text-foreground"
    onCancel={close} onClick={event => { if (event.target === event.currentTarget) close(); }}>
    <div className="flex items-center gap-2 border-b border-border px-4 py-3">
      <Keyboard size={16} aria-hidden /><h2 className="flex-1 text-sm font-semibold" id="shortcut-title">Keyboard shortcuts</h2>
      <Button variant="ghost" size="icon-sm" aria-label="Close" onClick={close}><X size={15} aria-hidden /></Button>
    </div>
    <div className="max-h-[min(60dvh,480px)] overflow-auto px-5" tabIndex={0}>
      {groups.map(([title, rows]) => <div key={title} className="border-b border-border py-3 last:border-0">
        <h3 className="mb-1 text-xs font-medium text-muted-foreground">{title}</h3>
        {rows.map(([label, keys]) => <div key={label} className="flex items-center justify-between gap-2 py-1">{label}<Keys keys={keys} /></div>)}
      </div>)}
    </div>
    <div className="flex items-center justify-between gap-2 border-t border-border px-5 py-3">
      <span>Single-key shortcuts<span className="block text-xs text-muted-foreground">Includes {workspace ? '?, /, J, K' : '?, /'} and G sequences. {modifier}K always works.</span></span>
      <Switch aria-label="Single-key shortcuts" checked={enabled} onCheckedChange={toggle} />
    </div>
  </dialog>, document.body);
}
