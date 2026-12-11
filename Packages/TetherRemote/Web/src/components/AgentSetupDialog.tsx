// How to connect an agent to the host this page is paired with: the host writes each client's
// command or configuration (Settings ▸ Agents on the Mac has the same), with its own helper and,
// for a standalone host on its own socket, that socket. The agent runs on the host Mac.

import { Check, Copy, Sparkle } from 'lucide-react';
import { useEffect, useRef, useState, useSyncExternalStore } from 'react';
import type { AgentStore } from '../lib/agents.ts';
import { MacSelect } from '../ui/MacSelect.tsx';
import { useAgents } from './AgentTab.tsx';

export function AgentSetupDialog({ store }: { store: AgentStore }) {
  const open = useSyncExternalStore(store.subscribe, store.getSetupOpen);
  const { setup } = useAgents(store);
  const dialogRef = useRef<HTMLDialogElement>(null);
  const [client, setClient] = useState<string | null>(null);
  const [copied, setCopied] = useState<'copied' | 'failed' | null>(null);
  const chosen = setup.find((entry) => entry.client === client) ?? setup[0];

  useEffect(() => {
    const dialog = dialogRef.current;
    if (!dialog) return;
    if (open && !dialog.open) dialog.showModal();
    if (!open && dialog.open) dialog.close();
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
        <div className="flex items-center gap-2.5">
          <div className="flex items-center justify-center w-9 h-9 rounded-xl bg-accent/14 text-accent flex-none">
            <Sparkle className="w-4.5 h-4.5" strokeWidth={1.85} aria-hidden />
          </div>
          <div className="min-w-0">
            <h2 id="agent-setup-title" className="text-[14px] font-semibold text-primary">Connect an Agent</h2>
            <p className="text-[11.5px] text-secondary">
              On the Mac this page is connected to, so the agent can use its devices.
            </p>
          </div>
        </div>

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

        <div className="flex justify-end gap-2 pt-1">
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
