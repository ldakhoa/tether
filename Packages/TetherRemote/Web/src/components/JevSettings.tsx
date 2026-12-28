import { Trash2 } from 'lucide-react';
import { DestructiveButton } from '../ui/MacControls.tsx';
import { useEffect, useRef, useState } from 'react';
import type { Connection } from '../lib/connection.ts';
import { callToolMessage } from '../lib/tools.ts';
import { GET_JEV, SET_JEV, SET_JEV_KEY, jevChange, jevStatus } from '../lib/jev.ts';
import type { JevStatus } from '../lib/jev.ts';
import { MacSwitch } from '../ui/MacSwitch.tsx';

export interface JevProps {
  connection: Connection;
  tools: ReadonlySet<string>;
}

const changed = 'tether:jev-settings-changed';

/** Both entry points read the host. API keys never go into browser storage. */
export function JevSettings({ connection, tools, compact = false }: JevProps & { compact?: boolean }) {
  const [status, setStatus] = useState<JevStatus | null>(null);
  const [readFailed, setReadFailed] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const [editing, setEditing] = useState<'save' | 'remove' | null>(null);
  const key = useRef<HTMLInputElement>(null);
  const generation = useRef(0);

  useEffect(() => {
    setStatus(null);
    setReadFailed(false);
    setEditing(null);
    setBusy(false);
    setError('');
    let pending = false;
    async function refresh() {
      if (pending || document.hidden) return;
      const ticket = generation.current;
      pending = true;
      try {
        const result = await connection.request((id) => callToolMessage(id, '', GET_JEV));
        if (ticket === generation.current) {
          setStatus(jevStatus(result));
          setReadFailed(false);
        }
      } catch {
        if (ticket === generation.current) setReadFailed(true);
      } finally {
        pending = false;
      }
    }
    void refresh();
    const timer = window.setInterval(refresh, 5000);
    window.addEventListener(changed, refresh);
    window.addEventListener('focus', refresh);
    document.addEventListener('visibilitychange', refresh);
    return () => {
      generation.current++;
      window.clearInterval(timer);
      window.removeEventListener(changed, refresh);
      window.removeEventListener('focus', refresh);
      document.removeEventListener('visibilitychange', refresh);
    };
  }, [connection]);

  async function run(tool: string, args: Record<string, string>) {
    if (busy) return;
    const ticket = ++generation.current;
    setBusy(true);
    setError('');
    try {
      const answer = await connection.request((id) => callToolMessage(id, '', tool, args));
      if (generation.current !== ticket) return;
      setStatus(jevStatus(answer));
      if (tool === SET_JEV_KEY) setEditing(null);
      setReadFailed(false);
    } catch (err) {
      if (generation.current !== ticket) return;
      setError(tool === SET_JEV_KEY ? 'Could not update the key. Check the key and Keychain access on the Mac.'
        : err instanceof Error ? err.message : 'Could not change Jev settings.');
    } finally {
      if (generation.current === ticket) {
        generation.current++;
        setBusy(false);
        window.dispatchEvent(new Event(changed));
      }
    }
  }

  const legacyApp = status?.scope.startsWith('app:') ? status.scope.slice(4) : null;
  const disabled = busy || readFailed || !status;
  const toggle = (next: boolean) => { if (status) void run(SET_JEV, jevChange(status, next)); };
  return (
    <div className="flex flex-col gap-2.5 py-2.5 text-[12px] text-primary">
      <div className="flex items-center justify-between gap-3">
        <div className="min-w-0">
          <div className="font-medium">{compact ? 'Jev' : 'Use Jev for Ambiguous Taps'}</div>
          <div className="text-[11.5px] leading-snug text-secondary mt-0.5 break-words">
            {legacyApp ? 'Only in ' + legacyApp + ' on iOS Simulator.'
              : compact ? 'All apps on iOS Simulator' : 'Applies to all apps on iOS Simulator. Agents try local matches first.'}
          </div>
        </div>
        <MacSwitch ariaLabel="Use Jev for Ambiguous Taps" checked={!!status && status.scope !== 'off'}
          disabled={disabled} onCheckedChange={toggle} />
      </div>
      {legacyApp && <button type="button" className="push-button small self-start" disabled={disabled}
        onClick={() => toggle(true)}>Use in All Apps</button>}
      {readFailed ? <div role="status" className="text-secondary">Couldn’t read Jev settings. Retrying…</div>
        : !status && <div role="status" className="text-secondary">Waiting for Jev settings from the host…</div>}
      {status && !compact && tools.has(SET_JEV_KEY) && (
        <div className="flex flex-col gap-2 border-t border-separator pt-2">
          <div className="flex flex-wrap items-center gap-2">
            <div className="flex-1 min-w-[125px]">
              <div className="font-medium">OpenCode API Key</div>
              <div className="text-secondary text-[11.5px]">{!status.keychain ? 'Demo only' : status.hasKey === undefined
                ? 'Could not check Keychain' : status.hasKey ? 'Saved in Keychain on the Mac' : 'Optional for Jev 1.13 Free'}</div>
            </div>
            {status.keychain && !editing && <>
              {status.hasKey && <DestructiveButton icon={Trash2} className="small" disabled={busy}
                onClick={() => setEditing('remove')}>Remove…</DestructiveButton>}
              <button type="button" className="push-button small" disabled={busy || !window.isSecureContext}
                onClick={() => setEditing('save')}>{status.hasKey ? 'Replace Key…' : 'Add Key…'}</button>
            </>}
          </div>
          {!window.isSecureContext && <p className="text-secondary">Use HTTPS or localhost to enter a key.</p>}
          {editing === 'save' && <>
            <input type="password" ref={key} className="mac-input" disabled={busy} aria-label="OpenCode Console API key"
              placeholder="OpenCode Console API key" autoComplete="off" spellCheck={false} />
            <p className="text-secondary">The Mac host uses this key for Jev, including requests from paired clients.</p>
          </>}
          {editing === 'remove' && <p>Remove this host’s OpenCode API key from Keychain?</p>}
          {editing && <div className="flex justify-end gap-2">
            <button type="button" className="push-button small" disabled={busy} onClick={() => setEditing(null)}>Cancel</button>
            {editing === 'remove' ? (
              <DestructiveButton icon={Trash2} className="small" disabled={busy || readFailed}
                onClick={() => void run(SET_JEV_KEY, { action: 'remove' })}>Remove Key</DestructiveButton>
            ) : <button type="button" className="push-button small primary" disabled={busy || readFailed} onClick={() => {
              if (key.current && window.isSecureContext) {
                const apiKey = key.current.value.trim();
                key.current.value = '';
                if (!apiKey) { setError('Enter your OpenCode Console API key.'); return; }
                void run(SET_JEV_KEY, { action: 'save', apiKey });
              }
            }}>Save in Keychain</button>}
          </div>}
        </div>
      )}
      <p className="text-[11.5px] leading-snug text-secondary">
        {compact ? 'For unclear taps, OpenCode receives the goal and up to 32 button labels.'
          : 'For ambiguous taps, OpenCode receives the goal and up to 32 button labels. Labels may contain private information.'}
      </p>
      {error && <div className="text-error break-words" role="alert">{error}</div>}
    </div>
  );
}
