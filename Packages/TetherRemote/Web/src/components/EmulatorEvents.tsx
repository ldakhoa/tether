// The Settings tab's Calls and Messages section: a call or a text message that reaches an
// Android emulator, through incoming_call and incoming_sms.

import { useState } from 'react';
import { callArgs, messageArgs } from '../lib/emulatorEvents.ts';
import { replyText } from '../lib/tools.ts';
import { errorMessage } from '../types.ts';
import type { CallTool } from '../types.ts';

export function EmulatorEvents({ callTool, toolNames }: { callTool: CallTool; toolNames: ReadonlySet<string> }) {
  const canCall = toolNames.has('incoming_call');
  const canMessage = toolNames.has('incoming_sms');
  const [number, setNumber] = useState('');
  const [message, setMessage] = useState('');
  const [busy, setBusy] = useState(false);
  const [status, setStatus] = useState('');
  const [error, setError] = useState('');

  async function send(
    tool: 'incoming_call' | 'incoming_sms',
    checked: { args: Record<string, unknown> } | { error: string },
    done: string,
  ) {
    setStatus('');
    if ('error' in checked) {
      setError(checked.error);
      return;
    }
    setError('');
    setBusy(true);
    try {
      replyText(await callTool(tool, checked.args), 'reply');
      setStatus(done);
    } catch (failure) {
      setError(errorMessage(failure));
    } finally {
      setBusy(false);
    }
  }

  return (
    <section className="mac-card flex flex-col gap-2 px-2.5 py-2" aria-label="Calls and Messages">
      <h3 className="text-[11px] text-secondary">Calls and Messages</h3>
      <label className="flex items-center justify-between gap-2 text-[12px] text-primary">
        From
        <input
          type="tel"
          className="mac-input tabular-nums w-[60%]"
          placeholder="5550100"
          autoComplete="off"
          value={number}
          disabled={busy}
          onChange={(event) => setNumber(event.target.value)}
        />
      </label>
      {canCall && (
        <div className="flex items-center justify-between gap-2 text-[12px] text-primary">
          Call
          <div className="flex gap-1.5">
            <button type="button" className="push-button small" disabled={busy}
              onClick={() => void send('incoming_call', callArgs('ring', number), `Ringing from ${number.trim()}.`)}>
              Ring
            </button>
            <button type="button" className="push-button small" disabled={busy}
              onClick={() => void send('incoming_call', callArgs('end', number), 'Ended the call.')}>
              End
            </button>
          </div>
        </div>
      )}
      {canMessage && (
        <>
          <textarea
            className="mac-textarea thin-scroll min-h-[52px] font-sans text-[12px]"
            rows={2}
            aria-label="Message"
            placeholder="Your code is 123456."
            value={message}
            disabled={busy}
            onChange={(event) => setMessage(event.target.value)}
          />
          <button type="button" className="push-button small self-end" disabled={busy}
            onClick={() => void send('incoming_sms', messageArgs(number, message), `Delivered from ${number.trim()}.`)}>
            Send SMS
          </button>
        </>
      )}
      {status && <p className="text-[11px] text-secondary" role="status">{status}</p>}
      {error && <p className="text-[11px] text-error" role="alert">{error}</p>}
    </section>
  );
}
