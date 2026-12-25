import { useState } from 'react';
import { Input } from './components/ui/input.tsx';
import { NativeSelect } from './components/ui/native-select.tsx';
import { relayDraft } from './mailRelay.ts';

function RelayFields() {
  const [host, setHost] = useState('');
  const [from, setFrom] = useState('');
  const [transport, setTransport] = useState('tls');
  const [port, setPort] = useState('');
  const draft = relayDraft(host, from, transport, port);
  return <div className="mt-2 grid min-w-0 gap-3">
    <p className="detail">Prepare a JSON file for the hub computer. The draft stays in this browser until you close this section.
      Keep passwords on the hub computer.</p>
    <div className="grid grid-cols-[repeat(auto-fit,minmax(min(100%,13rem),1fr))] gap-2">
      <label>Relay DNS name<Input value={host} autoComplete="off" spellCheck={false} autoCapitalize="none"
        placeholder="smtp.example.com" aria-invalid={draft.field === 'host'} onChange={e => setHost(e.target.value)} /></label>
      <label>Sender address<Input value={from} autoComplete="off" spellCheck={false} autoCapitalize="none" inputMode="email"
        placeholder="fleet@example.com" aria-invalid={draft.field === 'from'} onChange={e => setFrom(e.target.value)} /></label>
      <label>Relay encryption<NativeSelect value={transport} onChange={e => setTransport(e.target.value)}>
        <option value="tls">TLS on connect</option>
        <option value="starttls">Required STARTTLS</option>
      </NativeSelect></label>
      <label>Relay port (optional)<Input value={port} inputMode="numeric" autoComplete="off"
        placeholder={transport === 'tls' ? '465' : '587'} aria-invalid={draft.field === 'port'} onChange={e => setPort(e.target.value)} /></label>
    </div>
    <div role="status">{draft.error ? <p className="text-error">{draft.error}</p>
      : draft.json ? 'Mail relay draft' : 'Enter a relay and sender to preview the settings.'}</div>
    {draft.json && <>
      <pre className="min-w-0 text-xs wrap-anywhere whitespace-pre-wrap select-all">{draft.json}</pre>
      <p>Set the hub's public address to HTTPS. On the hub computer, save the JSON in a private file.
        If the relay requires a sign-in, add <code>user</code> and <code>password_file</code> there.
        Keep any existing private CA setting.</p>
      <p>Set <code>TETHER_HUB_SMTP_CONFIG</code> to the file's absolute path, remove individual SMTP variables and restart the hub.</p>
    </>}
  </div>;
}

export function MailRelay() {
  const [open, toggle] = useState(false);
  return <details onToggle={event => toggle(event.currentTarget.open)}>
    <summary className="cursor-pointer font-medium">Prepare mail settings</summary>
    {open && <RelayFields />}
  </details>;
}
