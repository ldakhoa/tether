import { useEffect, useRef, useState } from 'react';
import type { Connection } from '../lib/connection.ts';
import type { Device } from '../types.ts';
import { parseForegroundApp } from '../lib/apps.ts';
import { callToolMessage, replyText } from '../lib/tools.ts';
import { GET_JEV, SET_JEV, SET_JEV_KEY, jevChange, jevSimulator, jevStatus, validBundleId } from '../lib/jev.ts';
import type { JevStatus } from '../lib/jev.ts';
import { MacSwitch } from '../ui/MacSwitch.tsx';

export interface JevProps {
  connection: Connection;
  device: Device | null;
  tools: ReadonlySet<string>;
}

const changed = 'tether:jev-settings-changed';

/** Both entry points read the host. Drafts and API keys never go into browser storage. */
export function JevSettings({ connection, device, tools, compact = false }: JevProps & { compact?: boolean }) {
  const [status, setStatus] = useState<JevStatus | null>(null);
  const [readFailed, setReadFailed] = useState(false);
  const [draft, setDraft] = useState('');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const [editing, setEditing] = useState<'save' | 'remove' | null>(null);
  const key = useRef<HTMLInputElement>(null);
  const generation = useRef(0);
  const simulator = tools.has('get_foreground_app') ? jevSimulator(device) : null;
  const selected = useRef(simulator);
  selected.current = simulator;

  useEffect(() => {
    setStatus(null);
    setReadFailed(false);
    setDraft('');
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

  async function run(tool: string, args: Record<string, string>, deviceId = '') {
    if (busy) return;
    const ticket = ++generation.current;
    setBusy(true);
    setError('');
    try {
      const answer = await connection.request((id) => callToolMessage(id, deviceId, tool, args));
      if (generation.current !== ticket) return;
      if (deviceId) {
        const id = parseForegroundApp(replyText(answer, 'foreground app'));
        if (!id || !validBundleId(id) || selected.current !== deviceId) throw new Error('Open a test app on the selected iOS simulator.');
        setDraft(id);
      } else {
        const updated = jevStatus(answer);
        if (tool === SET_JEV && !updated.bundleId) setDraft(args.expected);
        setStatus(updated);
        setEditing(null);
        setReadFailed(false);
      }
    } catch (err) {
      if (generation.current !== ticket) return;
      setError(tool === SET_JEV_KEY ? 'Could not update the key. Check the key and Keychain access on the Mac.'
        : err instanceof Error ? err.message : 'Could not change Jev settings.');
    } finally {
      if (generation.current === ticket) {
        generation.current++;
        setBusy(false);
        if (!deviceId) window.dispatchEvent(new Event(changed));
      }
    }
  }

  const enabled = Boolean(status?.bundleId);
  const valid = validBundleId(draft.trim());
  const title = compact ? 'Jev' : 'Use Jev for Ambiguous Taps';
  return (
    <div className="flex flex-col gap-2 py-2.5 text-[12px] text-primary">
      <div className="flex items-start justify-between gap-3">
        <div className="min-w-0">
          <div className="font-medium">{title}</div>
          {enabled && <div className="mt-0.5 font-mono text-[11px] break-all select-text">{status?.bundleId}</div>}
          <p className="text-[11.5px] leading-snug text-secondary mt-1">
            On iOS Simulator, Tether shares the tap goal and up to 32 button labels with Jev via OpenCode. Labels can contain private information.
          </p>
        </div>
        <MacSwitch ariaLabel="Use Jev for Ambiguous Taps" checked={enabled}
          disabled={busy || readFailed || !status || (!enabled && !valid)}
          onCheckedChange={(next) => { if (status) void run(SET_JEV, jevChange(status, next, draft)); }} />
      </div>
      {readFailed ? <div role="status" className="text-secondary">Couldn’t read Jev settings. Retrying…</div>
        : !status && <div role="status" className="text-secondary">Waiting for Jev settings from the host…</div>}
      {status && !enabled && (
        <>
          <div className="flex items-center gap-2 flex-wrap">
            <input className="mac-input flex-1 min-w-[130px]" aria-label="App Bundle ID" placeholder="App bundle ID"
              value={draft} onChange={(e) => { setDraft(e.target.value); setError(''); }} disabled={busy}
              autoCapitalize="off" spellCheck={false} autoComplete="off" />
            {simulator && <button type="button" className="push-button small" disabled={busy}
              onClick={() => { setDraft(''); void run('get_foreground_app', {}, simulator); }}>Use Current App</button>}
          </div>
          {draft && !valid && <span className="text-error">Enter one non-system app bundle ID.</span>}
        </>
      )}
      {status && !compact && tools.has(SET_JEV_KEY) && (
        <div className="flex flex-col gap-2 border-t border-separator pt-2">
          <div className="flex flex-wrap items-center gap-2">
            <div className="flex-1 min-w-[125px]">
              <div>OpenCode API Key</div>
              <div className="text-secondary text-[11.5px]">{!status.keychain ? 'Demo only' : status.hasKey === undefined
                ? 'Could not check Keychain' : status.hasKey ? 'Saved in Keychain on the Mac' : 'Optional for Jev 1.13 Free'}</div>
            </div>
            {status.keychain && !editing && <>
              {status.hasKey && <button type="button" className="push-button small" disabled={busy}
                onClick={() => setEditing('remove')}>Remove…</button>}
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
            <button type="button" className="push-button small primary" disabled={busy || readFailed} onClick={() => {
              if (editing === 'remove') void run(SET_JEV_KEY, { action: 'remove' });
              else if (key.current && window.isSecureContext) {
                const apiKey = key.current.value.trim();
                key.current.value = '';
                if (!apiKey) { setError('Enter your OpenCode Console API key.'); return; }
                void run(SET_JEV_KEY, { action: 'save', apiKey });
              }
            }}>{editing === 'remove' ? 'Remove Key' : 'Save in Keychain'}</button>
          </div>}
        </div>
      )}
      {error && <div className="text-error break-words" role="alert">{error}</div>}
    </div>
  );
}
