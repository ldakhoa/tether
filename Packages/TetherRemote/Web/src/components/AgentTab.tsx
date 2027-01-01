// The Agent tab, as the Mac's: the MCP server row, a way to connect an agent while none is
// connected, and the Activity list with Clear. Its rows are also the MCP pill's popover's.

import { browserPreview } from '../lib/browserPreview.ts';
import { DestructiveButton } from '../ui/MacControls.tsx';
import { Trash2, CircleCheck, CircleX, Hand, LoaderCircle } from 'lucide-react';
import { useSyncExternalStore } from 'react';
import {
  NO_AGENTS, emptyActivityText, serverStatusText, timingText, visibleEntries,
} from '../lib/agents.ts';
import type { AgentActivity, AgentServerInfo, AgentStore, AgentsState } from '../lib/agents.ts';
import { isLinuxHost } from '../lib/host.ts';
import { MacSwitch } from '../ui/MacSwitch.tsx';
import { MacTooltip } from '../ui/MacTooltip.tsx';
import { JevSettings, type JevProps } from './JevSettings.tsx';

const noStore = () => () => {};
const noAgents = () => NO_AGENTS;

/** The host's agent activity, or none without a store. */
export function useAgents(store: AgentStore | null): AgentsState {
  return useSyncExternalStore(store?.subscribe ?? noStore, store?.getSnapshot ?? noAgents);
}

const switchNote = () => (browserPreview ? 'Start or stop agent access with Tether Preview.'
  : isLinuxHost() ? 'The MCP server runs as long as Tether does.'
  : 'Only the person at the Mac can turn the MCP server on or off.');

/** "MCP Server", its status, and its switch, which a browser cannot change. */
export function McpServerRow({ server }: { server: AgentServerInfo }) {
  const status = serverStatusText(server);
  const dot = server.status === 'failed' ? 'bg-error' : server.status === 'running' ? 'bg-success' : 'bg-secondary';
  return (
    <div className="flex items-start justify-between gap-2 px-2.5 py-2">
      <div className="flex flex-col gap-0.5 min-w-0">
        <span className="text-[12px] text-primary">MCP Server</span>
        <span className="flex items-center gap-1.5 min-w-0 text-[11px] text-secondary">
          <span className={`w-1.5 h-1.5 rounded-full flex-none ${dot}`} aria-hidden="true" />
          <span id="agent-server-status" className="truncate select-text" title={status}>{status}</span>
        </span>
      </div>
      <MacTooltip label={switchNote()}>
        <span className="flex-none">
          <MacSwitch
            id="agent-server-switch"
            ariaLabel="MCP Server"
            checked={server.status !== 'stopped'}
            disabled
            onCheckedChange={() => {}}
          />
        </span>
      </MacTooltip>
    </div>
  );
}

/** Points to the Set Up dialog, for someone with no agent connected yet. */
export function ConnectAgentRow({ onSetUp }: { onSetUp: () => void }) {
  return (
    <div className="flex items-center justify-between gap-2 px-2.5 py-2">
      <div className="flex flex-col gap-0.5 min-w-0">
        <span className="text-[12px] text-primary">Connect an Agent</span>
        <span className="text-[11px] text-secondary">Claude Code, Codex, Cursor, VS Code and more</span>
      </div>
      <button id="agent-set-up" type="button" className="push-button small flex-none" onClick={onSetUp}>
        Set Up…
      </button>
    </div>
  );
}

function OutcomeIcon({ entry }: { entry: AgentActivity }) {
  const icon = 'w-3.5 h-3.5';
  switch (entry.outcome) {
    case 'running':
      return <LoaderCircle className={`${icon} text-secondary motion-safe:animate-spin`} aria-label="Running" />;
    case 'succeeded':
      return <CircleCheck className={`${icon} text-success`} aria-label="Succeeded" />;
    case 'failed':
      return <CircleX className={`${icon} text-error`} aria-label="Failed" />;
    case 'denied':
      return <Hand className={`${icon} text-warning`} aria-label="Denied" />;
  }
}

/** One call: its outcome, tool, time and duration, summary, and why it failed. */
export function ActivityRow({ entry }: { entry: AgentActivity }) {
  return (
    <li className="agent-activity flex items-start gap-2 px-2.5 py-[7px]" data-outcome={entry.outcome}>
      <span className="flex-none w-3.5 pt-[2px]"><OutcomeIcon entry={entry} /></span>
      <div className="flex flex-col gap-0.5 min-w-0 flex-1">
        <div className="flex items-baseline justify-between gap-1.5 min-w-0">
          <span className="font-mono text-[12px] font-medium text-primary truncate">{entry.tool}</span>
          <span className="flex-none text-[10px] text-secondary tabular-nums">{timingText(entry)}</span>
        </div>
        <span className="font-mono text-[10.5px] text-secondary line-clamp-2 break-words">{entry.summary}</span>
        {entry.outcome === 'failed' && entry.message && (
          <span className="text-[11px] text-error line-clamp-3 break-words">{entry.message}</span>
        )}
      </div>
    </li>
  );
}

export function AgentPanel({ store, jev }: { store: AgentStore; jev: JevProps | null }) {
  const agents = useAgents(store);
  const entries = visibleEntries(agents);
  const { server } = agents;
  return (
    <div className="flex flex-1 flex-col gap-1 min-h-0 overflow-y-auto thin-scroll">
      <div className="mac-card flex-none mt-0.5">
        <McpServerRow server={server} />
        {jev && <div className="border-t border-separator px-2.5"><JevSettings {...jev} compact /></div>}
      </div>
      {/* The way to setup is for someone with no agent yet; once one is connected it only
          takes room from the list. */}
      {(server.status !== 'running' || server.agents === 0) && (
        <div className="mac-card flex-none mt-1.5">
          <ConnectAgentRow onSetUp={() => store.setSetupOpen(true)} />
        </div>
      )}
      <div className="flex flex-none items-center justify-between gap-2 px-1 pt-2.5">
        <h3 id="agent-activity-heading" className="text-[11px] font-semibold text-secondary">Activity</h3>
        <MacTooltip label="Clear the list in this browser. The Mac keeps its own.">
          <DestructiveButton icon={Trash2} className="small" id="agent-activity-clear"
            disabled={!entries.length}
            onClick={() => store.clear()}
          >
            Clear
          </DestructiveButton>
        </MacTooltip>
      </div>
      {entries.length ? (
        <div className="mac-card flex-[0_1_auto] min-h-0 overflow-y-auto thin-scroll mb-3">
          <ul id="agent-activity" className="divide-y divide-separator" aria-labelledby="agent-activity-heading">
            {entries.map((entry) => <ActivityRow key={entry.id} entry={entry} />)}
          </ul>
        </div>
      ) : (
        <p id="agent-activity-empty" className="px-2 py-6 text-center text-[12px] text-secondary">
          {emptyActivityText(server)}
        </p>
      )}
    </div>
  );
}
