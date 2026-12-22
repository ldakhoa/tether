// The MCP pill at the end of the bar under the mirror, as on the Mac: shown while the host's MCP
// server is on, filled with the accent, its sparkle pulsing while an agent acts on this device. Its
// popover has the server, the agents connected, this device's latest calls and the way to the rest.
// It keeps one size whatever it shows, so the capsules beside it never move.

import { MacTooltip } from '../ui/MacTooltip.tsx';
import { Popover } from '@base-ui/react/popover';
import { Sparkle } from 'lucide-react';
import { agentCountText, entriesFor, serverIsOn, serverStatusText } from '../lib/agents.ts';
import type { AgentStore } from '../lib/agents.ts';
import { ActivityRow, McpServerRow, useAgents } from './AgentTab.tsx';

interface McpPillProps {
  store: AgentStore | null;
  deviceId: string;
  onShowAllActivity: () => void;
}

export function McpPill({ store, deviceId, onShowAllActivity }: McpPillProps) {
  const agents = useAgents(store);
  if (!store || !serverIsOn(agents)) return null;
  const driving = agents.driving.includes(deviceId);
  const status = serverStatusText(agents.server);
  const recent = entriesFor(agents, deviceId);
  return (
    <Popover.Root modal={false}>
      <MacTooltip label={status} side="top" wrap>
        <Popover.Trigger
          id="mcp-pill"
          type="button"
          aria-label="MCP Server"
          aria-description={status}
          data-driving={driving ? 'true' : undefined}
          className="flex flex-none items-center justify-center gap-[5px] h-[36px] px-3.5 rounded-full border-0 bg-accent text-on-accent hover:bg-accent-hover text-[13px] font-semibold whitespace-nowrap transition-colors max-[520px]:px-[11px] @max-[408px]/device-bar:px-[11px]"
        >
          <Sparkle
            className={`w-[14px] h-[14px] flex-none ${driving ? 'motion-safe:animate-pulse' : ''}`}
            strokeWidth={2.2}
            aria-hidden
          />
          <span className="max-[520px]:sr-only @max-[408px]/device-bar:sr-only">MCP</span>
        </Popover.Trigger>
      </MacTooltip>

      <Popover.Portal>
        <Popover.Positioner side="top" align="end" sideOffset={8} collisionPadding={8} className="z-50 outline-none">
          <Popover.Popup
            id="mcp-popover"
            className="mac-popover w-[min(320px,calc(100vw-16px))] max-h-[min(70vh,520px)] overflow-y-auto thin-scroll p-3 flex flex-col outline-none"
          >
            <div className="mac-card divide-y divide-separator">
              <McpServerRow server={agents.server} />
              <div className="flex flex-col gap-0.5 px-2.5 py-2">
                <span className="text-[12px] text-primary">Agents</span>
                <span className="text-[11px] text-secondary">{agentCountText(agents.server)}</span>
              </div>
            </div>
            <h3 className="px-1 pt-3 pb-1.5 text-[11px] font-semibold text-secondary">On This Device</h3>
            {recent.length ? (
              <ul className="mac-card divide-y divide-separator">
                {recent.map((entry) => <ActivityRow key={entry.id} entry={entry} />)}
              </ul>
            ) : (
              <p className="py-3.5 text-center text-[12px] text-secondary">No agent has acted on this device yet.</p>
            )}
            <div className="flex items-center justify-between gap-2 pt-3">
              <Popover.Close
                id="mcp-connect"
                type="button"
                className="push-button small"
                onClick={() => store.setSetupOpen(true)}
              >
                Connect an Agent…
              </Popover.Close>
              <Popover.Close id="mcp-show-all" type="button" className="push-button small" onClick={onShowAllActivity}>
                Show All Activity
              </Popover.Close>
            </div>
          </Popover.Popup>
        </Popover.Positioner>
      </Popover.Portal>
    </Popover.Root>
  );
}
