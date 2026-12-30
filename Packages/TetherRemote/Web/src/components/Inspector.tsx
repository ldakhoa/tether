// Shared inspector chrome. Each host supplies its capabilities and tab contents.
import { Component, useRef, useState, type KeyboardEvent, type ReactNode } from 'react';
import { inspectorFocus, restoreInspectorFocus } from '../lib/inspectorFocus.ts';
import type { VisibleInspectorTab } from '../lib/tools.ts';
import { MacTooltip, MacTooltipGroup } from '../ui/MacTooltip.tsx';
import { Icon } from './Icon.tsx';

interface InspectorProps {
  visibleTabs: readonly VisibleInspectorTab[];
  activeTab: string;
  showTab: (id: string) => void;
  onResizeStart?: (event: React.PointerEvent<HTMLDivElement>) => void;
  fleet?: boolean;
  shown: boolean;
  label: string;
  children: ReactNode;
}

export class Inspector extends Component<InspectorProps, unknown, Element | null> {
  override getSnapshotBeforeUpdate(previous: InspectorProps) {
    return previous.fleet ? inspectorFocus(document) : null;
  }

  override componentDidUpdate(_previous: InspectorProps, _state: unknown, focused: Element | null) {
    restoreInspectorFocus(document, focused);
  }

  override render() {
    const { label, shown, children } = this.props;
    return (
      <aside id="tools" className="inspector" aria-label={label} hidden={!shown}>
        <InspectorHeader {...this.props} />
        {children}
      </aside>
    );
  }
}

function InspectorHeader({ shown, visibleTabs, activeTab, showTab, onResizeStart }: InspectorProps) {
  const [resizing, setResizing] = useState(false);
  const tabButtonRefs = useRef<Record<string, HTMLButtonElement | null>>({});

  function handleTabKeyDown(event: KeyboardEvent<HTMLButtonElement>) {
    const directions: Record<string, number> = { ArrowRight: 1, ArrowDown: 1, ArrowLeft: -1, ArrowUp: -1 };
    const step = directions[event.key];
    if (!step) return;
    event.preventDefault();
    const tabIds = visibleTabs.map(tab => tab.id);
    const index = tabIds.indexOf(activeTab);
    const next = tabIds[(index + step + tabIds.length) % tabIds.length];
    showTab(next);
    tabButtonRefs.current[next]?.focus();
  }

  return (
    <>
      {onResizeStart && (
        <div
          className="resize-handle resize-handle-left"
          role="separator"
          aria-orientation="vertical"
          aria-label="Resize inspector"
          onPointerDown={onResizeStart}
          onGotPointerCapture={() => setResizing(true)}
          onLostPointerCapture={() => setResizing(false)}
        />
      )}

      <MacTooltipGroup disabled={!shown || resizing}>
      {/* A scrollable glass surface paints into a sibling canvas. Anchor both
          to the centered header when the inspector grows past the tab width. */}
      <header className="relative isolate flex h-[52px] w-[calc(100%-1rem)] max-w-[366px] flex-none self-center items-center">
        <div
          className="capsule w-full min-w-0 gap-0 overflow-x-auto no-scrollbar"
          role="tablist"
          aria-label="Inspector"
        >
          {visibleTabs.map((tab) => {
            const selected = tab.id === activeTab;
            return (
              <MacTooltip key={tab.id} label={tab.title}>
                <button
                  ref={(el) => { tabButtonRefs.current[tab.id] = el; }}
                  id={`tab-${tab.id}`}
                  type="button"
                  className="grid flex-1 place-items-center min-w-6 h-7 p-0 border-0 rounded-full bg-transparent text-secondary hover:bg-hover hover:text-primary aria-selected:bg-pressed aria-selected:text-primary transition-colors"
                  role="tab"
                  data-tab={tab.id}
                  aria-controls={`panel-${tab.id}`}
                  aria-selected={selected}
                  aria-label={tab.title}
                  tabIndex={selected ? 0 : -1}
                  onClick={() => showTab(tab.id)}
                  onKeyDown={handleTabKeyDown}
                >
                  <Icon name={tab.icon} className="icon size-4" />
                </button>
              </MacTooltip>
            );
          })}
        </div>
      </header>
      </MacTooltipGroup>
    </>
  );
}
