// How to connect an agent to the host this page is paired with: the host writes each client's
// command or configuration (Settings ▸ Agents on the Mac has the same), with its own helper and,
// for a standalone host on its own socket, that socket. The agent runs on the host Mac.

import { browserPreview } from '../lib/browserPreview.ts';
import { Check, Copy } from 'lucide-react';
import { DialogHeader, useModal } from '../ui/MacDialog.tsx';
import { useEffect, useState, useSyncExternalStore } from 'react';
import type { AgentStore } from '../lib/agents.ts';
import { hostComputer } from '../lib/host.ts';
import { MacSelect } from '../ui/MacSelect.tsx';
import { useAgents } from './AgentTab.tsx';

export function AgentSetupDialog({ store }: { store: AgentStore }) {
  const open = useSyncExternalStore(store.subscribe, store.getSetupOpen);
  const { setup } = useAgents(store);
  const dialogRef = useModal(open);
  const [client, setClient] = useState<string | null>(null);
  const [copied, setCopied] = useState<'copied' | 'failed' | null>(null);
  const chosen = setup.find((entry) => entry.client === client) ?? setup[0];

  useEffect(() => {
    if (!open) setCopied(null);
  }, [open]);

  function copy() {
    if (!chosen) return;
    if (!navigator.clipboard) {
      setCopied('failed');
      return;
    }
    navigator.clipboard.writeText(chosen.snippet)
      .then(() => setCopied('copied'))
      .catch(() => setCopied('failed'));
  }

  return (
    <dialog
      ref={dialogRef}
      id="agent-setup-dialog"
      className="dialog"
      aria-labelledby="agent-setup-title"
      onClose={() => store.setSetupOpen(false)}
    >
      <div className="flex flex-col gap-3">
        <DialogHeader id="agent-setup-title" title="Connect an Agent"
          subtitle={browserPreview
            ? 'Connect a local agent to the simulator you select in this tab.'
            : `Set up the agent on the ${hostComputer()} this page is connected to so it can use that ${hostComputer()}’s devices.`} />

        {chosen ? (
          <>
            <MacSelect
              id="agent-setup-client"
              variant="boxed"
              ariaLabel="Agent"
              value={chosen.client}
              options={setup.map((entry) => ({ value: entry.client, label: entry.client }))}
              align="start"
              className="w-full"
              container={dialogRef}
              onValueChange={(next) => {
                setClient(next);
                setCopied(null);
              }}
            />
            <pre
              id="agent-setup-snippet"
              className="mac-card m-0 max-h-[220px] overflow-auto thin-scroll px-2.5 py-2 font-mono text-[11px] leading-[1.45] text-primary whitespace-pre-wrap break-all select-text"
            >
              {chosen.snippet}
            </pre>
            <p id="agent-setup-hint" className="text-[11.5px] text-secondary" role="status">
              {copied === 'failed' ? 'This browser did not let the page copy it. Select the text and copy it.' : chosen.hint}
            </p>
          </>
        ) : (
          <p className="text-[12px] text-secondary">This host does not say how to connect an agent.</p>
        )}

        <div className="dialog-actions pt-1">
          <button type="button" className="push-button" onClick={() => store.setSetupOpen(false)}>Done</button>
          {chosen && (
            <button id="agent-setup-copy" type="button" className="push-button primary gap-1.5" onClick={copy}>
              {copied === 'copied'
                ? <Check className="w-3.5 h-3.5" strokeWidth={2} aria-hidden />
                : <Copy className="w-3.5 h-3.5" strokeWidth={1.85} aria-hidden />}
              {copied === 'copied' ? 'Copied' : 'Copy'}
            </button>
          )}
        </div>
      </div>
    </dialog>
  );
}
