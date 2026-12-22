import { ChevronDown, ChevronUp, X } from 'lucide-react';
import { useContext, useLayoutEffect, useRef, useState, type ReactNode } from 'react';
import { Button } from './components/ui/button.tsx';
import { FilterShortcuts } from './Filters.tsx';
import { Keys } from './ShortcutGuide.tsx';
import { listMove } from './listKeys.ts';

type Kind = 'build' | 'run';

export function usePreviewSelection<Identifier extends string | number>(kind: Kind) {
  const [selected, select] = useState<Identifier | null>(null);
  const restore = useRef<string | null>(null);
  useLayoutEffect(() => {
    if (!restore.current) return;
    const row = Array.from(document.querySelectorAll<HTMLElement>('[data-list-key]')).find(item => item.dataset.listKey === restore.current);
    restore.current = null;
    const group = row?.closest('details');
    if (group) group.open = true;
    row?.focus({ preventScroll: true });
    row?.closest('article')?.scrollIntoView({ block: 'nearest' });
  }, [selected]);
  function close() {
    restore.current = `${kind}:${selected}`;
    select(null);
  }
  return { selected, select, close };
}

export function PreviewDialog({ kind, itemKey, index, count, move, open, close, children, action }: {
  kind: Kind; itemKey: string | number; index: number; count: number;
  move: (offset: number) => void; open: () => void; close: () => void; children: ReactNode; action: ReactNode;
}) {
  const enabled = useContext(FilterShortcuts);
  const dialog = useRef<HTMLDialogElement>(null);
  const heading = useRef<HTMLHeadingElement>(null);
  useLayoutEffect(() => {
    const popup = dialog.current!;
    popup.showModal();
    return () => popup.close();
  }, []);
  useLayoutEffect(() => { heading.current?.focus({ preventScroll: true }); }, [itemKey]);
  return <dialog ref={dialog} aria-labelledby={`preview-${kind}-title`} className="fleet-preview w-[min(560px,94vw)] p-0"
    onCancel={event => { event.preventDefault(); close(); }} onClick={event => { if (event.target === event.currentTarget) close(); }}
    onKeyDown={event => {
      const action = listMove(event.nativeEvent, false, enabled);
      if (action === 'next' || action === 'previous') {
        event.preventDefault();
        move(action === 'next' ? 1 : -1);
      } else if (event.target === heading.current && !event.nativeEvent.isComposing && !event.altKey && !event.ctrlKey && !event.metaKey && !event.shiftKey) {
        if (event.key === ' ') { event.preventDefault(); if (!event.repeat) close(); }
        if (event.key === 'Enter') { event.preventDefault(); if (!event.repeat) open(); }
      }
    }}>
    <div className="fleet-preview-frame" data-kind={kind}>
      <div className="flex items-center border-b border-input py-2">
        <h2 id={`preview-${kind}-title`} ref={heading} tabIndex={-1} className="flex-1 outline-none" aria-live="polite" aria-atomic="true">
          {kind === 'run' ? 'Run' : 'Build'} preview <span className="ml-1 text-xs text-muted-foreground tabular-nums">{index + 1} of {count}</span>
        </h2>
        <Button variant="ghost" size="icon-sm" aria-label={`Previous ${kind}`} disabled={!index} onClick={() => move(-1)}><ChevronUp size={16} /></Button>
        <Button variant="ghost" size="icon-sm" aria-label={`Next ${kind}`} disabled={index === count - 1} onClick={() => move(1)}><ChevronDown size={16} /></Button>
        <span className="mx-1 h-4 w-px bg-input" aria-hidden />
        <Button variant="ghost" size="icon-sm" aria-label="Close preview" onClick={close}><X size={15} /></Button>
      </div>
      <div key={itemKey} className="fleet-preview-body thin-scroll overflow-y-auto overscroll-contain">
        {children}
      </div>
      <footer className="flex items-center justify-between gap-2 border-t border-input py-3">
        <span className="flex items-center gap-2 text-xs text-secondary"><Keys keys={['↑', '↓']} />Switch {kind}</span>
        {action}
      </footer>
    </div>
  </dialog>;
}
