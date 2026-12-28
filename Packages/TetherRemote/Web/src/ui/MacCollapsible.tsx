// Disclosure rows and grouped inspector cards built on Base UI Collapsible.

import { Collapsible } from '@base-ui/react/collapsible';
import { ChevronRight } from 'lucide-react';
import type { ReactNode } from 'react';

function DisclosureChevron() {
  return (
    <ChevronRight
      className="w-3.5 h-3.5 flex-none text-secondary transition-transform duration-150 group-data-[panel-open]:rotate-90"
      strokeWidth={2}
      aria-hidden
    />
  );
}

export function MacDisclosure({ title, className, children, defaultOpen }: {
  defaultOpen?: boolean;
  title: string;
  className?: string;
  children: ReactNode;
}) {
  return (
    <Collapsible.Root className={className} defaultOpen={defaultOpen}>
      <Collapsible.Trigger type="button"
        className="group flex w-full items-center gap-1.5 px-3 py-2 rounded-[8px] text-left focus-visible:-outline-offset-2">
        <DisclosureChevron />
        {title}
      </Collapsible.Trigger>
      <Collapsible.Panel className="mac-collapsible-panel">
        <div className="px-3 pt-1 pb-2">{children}</div>
      </Collapsible.Panel>
    </Collapsible.Root>
  );
}

interface MacCollapsibleCardProps {
  icon?: ReactNode;
  title: string;
  summary?: string;
  action?: ReactNode;
  defaultOpen?: boolean;
  ariaLabelledBy?: string;
  children: ReactNode;
}

export function MacCollapsibleCard({
  icon,
  title,
  summary,
  action,
  defaultOpen = false,
  ariaLabelledBy,
  children,
}: MacCollapsibleCardProps) {
  return (
    // Never squeezed by a scrolling column: with the overflow hidden that cuts off what is inside.
    <section className="mac-card flex-none overflow-hidden" aria-labelledby={ariaLabelledBy}>
      <Collapsible.Root defaultOpen={defaultOpen}>
        <div className="flex items-center gap-1.5 min-h-[36px] px-2.5 py-1">
          <Collapsible.Trigger className="group flex flex-1 items-center gap-2 min-w-0 py-0.5 text-left rounded-[6px] hover:text-primary transition-colors">
            <DisclosureChevron />
            {icon && <span className="flex-none text-secondary">{icon}</span>}
            <h3
              id={ariaLabelledBy}
              className="text-[12px] font-medium text-primary truncate"
            >
              {title}
            </h3>
            {summary && (
              <span className="ml-auto text-[11px] text-secondary truncate max-w-[110px]">
                {summary}
              </span>
            )}
          </Collapsible.Trigger>
          {action && <div className="flex-none">{action}</div>}
        </div>
        <Collapsible.Panel className="mac-collapsible-panel">
          <div className="px-2.5 pb-2.5 pt-2 border-t border-separator flex flex-col gap-2">
            {children}
          </div>
        </Collapsible.Panel>
      </Collapsible.Root>
    </section>
  );
}
