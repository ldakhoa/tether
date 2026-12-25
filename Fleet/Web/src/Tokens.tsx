import { FleetTokens } from './FleetTokens.tsx';
import { KeyRound, Monitor, Plus } from 'lucide-react';
import { useEffect, useLayoutEffect, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import { Badge } from './components/ui/badge.tsx';
import { Button } from './components/ui/button.tsx';
import { Input } from './components/ui/input.tsx';
import { Choice, SearchField } from './Filters.tsx';
import { allowedAccess, filterTokens, tokenRequest, tokenStatus, type TokenInfo, type TokenSettings } from './tokenSettings.ts';

const lifetimes = [7, 30, 60, 90].map(days => ({ value: String(days), label: `${days} days` })).concat([
  { value: 'custom', label: 'Custom' }, { value: 'never', label: 'No expiration' },
]);
const filters = [
  { value: '', label: 'All tokens' }, { value: 'active', label: 'Active' },
  { value: 'soon', label: 'Expires within 7 days' }, { value: 'permanent', label: 'No expiration' },
  { value: 'expired', label: 'Expired' },
];
const date = new Intl.DateTimeFormat(undefined, { dateStyle: 'medium', timeStyle: 'short' });

function CreateToken({ settings, close }: { settings: TokenSettings; close: (saved: boolean) => void }) {
  const input = useRef<HTMLInputElement>(null);
  const submit = useRef<HTMLButtonElement>(null);
  const [name, setName] = useState('');
  const [access, setAccess] = useState('view');
  const [lifetime, setLifetime] = useState('30');
  const [custom, setCustom] = useState('30');
  const [saving, setSaving] = useState(false);
  const options = allowedAccess(settings.role);
  const admin = access === 'administrator';
  const limit = admin ? 90 : 365;
  const fields = tokenRequest(settings.role, name, access, lifetime, custom);
  useLayoutEffect(() => input.current?.focus(), []);
  return <form className="border-y border-border py-4" aria-label="New token" onKeyDown={event => {
    if (event.key === 'Escape' && !saving && !event.nativeEvent.isComposing) close(false);
  }} onSubmit={async event => {
    event.preventDefault();
    if (!fields || !submit.current || saving) return;
    setSaving(true);
    try {
      if (await settings.create(submit.current, fields)) close(true);
    } finally { setSaving(false); }
  }}>
    <label>{access === 'host' ? 'Mac name' : 'Token name'}
      <Input ref={input} required maxLength={60} autoComplete="off" disabled={saving} value={name} onChange={event => setName(event.target.value)} />
    </label>
    <div className="flex flex-wrap gap-3">
      <label className="flex-1 basis-44">Access
        <Choice ariaLabel="Access" value={access} options={options} disabled={saving} onValueChange={value => {
          if (value === 'administrator' && lifetime === 'never') setLifetime('30');
          setAccess(value);
        }} />
      </label>
      <label className="flex-1 basis-36">Expires after
        <Choice ariaLabel="Expires after" value={lifetime} options={admin ? lifetimes.filter(item => item.value !== 'never') : lifetimes} disabled={saving} onValueChange={setLifetime} />
      </label>
      {lifetime === 'custom' && <label className="basis-28">Days (1–{limit})
        <Input type="number" min={1} max={limit} step={1} required disabled={saving} value={custom} onChange={event => setCustom(event.target.value)} />
      </label>}
    </div>
    <div className="text-xs text-secondary" role="status">
      {options.find(option => option.value === access)?.hint}
      {lifetime === 'never' && <p className="mt-1 text-warning">This token won’t expire. For CI, choose 90 days or less.</p>}
    </div>
    <div className="flex flex-wrap justify-end gap-2">
      <Button variant="outline" disabled={saving} onClick={() => close(false)}>Cancel</Button>
      <Button ref={submit} type="submit" disabled={saving || !fields}>Create token</Button>
    </div>
  </form>;
}

type Readiness = {
  status: string;
  advice: string;
  items: { sessionId: string; name: string; host: string; workerImage?: string; status: string; reason: string; missing: string[]; unknown?: string[]; requirements?: Record<string, { actual: string | null; source: string }> }[];
};

function DeviceReadiness({ id }: { id: string }) {
  const [report, setReport] = useState<Readiness>();
  const [pending, setPending] = useState(false);
  const [error, setError] = useState('');
  const current = useRef<AbortController | null>(null);
  useEffect(() => () => current.current?.abort(), []);
  return <details className="detail" onToggle={event => {
    if (!event.currentTarget.open) {
      current.current?.abort();
      setReport(undefined);
      setPending(false);
      setError('');
    }
  }}>
    <summary className="cursor-pointer">Check device readiness</summary>
    <form className="my-2 flex flex-wrap items-end gap-2" onChange={() => setReport(undefined)}
      onSubmit={async event => {
        event.preventDefault();
        const params = new URLSearchParams({ tokenId: id });
        new FormData(event.currentTarget).forEach((value, key) => {
          if (typeof value === 'string' && value.trim()) params.set(key, value.trim());
        });
        current.current?.abort();
        const controller = current.current = new AbortController();
        setPending(true);
        setReport(undefined);
        setError('');
        try {
          const response = await fetch('/api/account/readiness?' + params, { cache: 'no-store', signal: controller.signal });
          if (!response.ok) throw new Error();
          const result: Readiness = await response.json();
          if (!controller.signal.aborted) setReport(result);
        } catch {
          if (!controller.signal.aborted) setError('Check your filters and device access, then try again.');
        } finally {
          if (!controller.signal.aborted) setPending(false);
        }
      }}>
      <fieldset className="flex flex-wrap gap-2" disabled={pending}>
        {Object.entries({ platform: 'Platform (ios or android)', kind: 'Kind (simulator or emulator)', model: 'Exact model',
          minOs: 'Minimum OS', maxOs: 'Maximum OS', capabilities: 'Capabilities (comma-separated)', require: 'Device traits (e.g. abi=arm64,form=phone)' }).map(([key, label]) =>
          <label key={key}>{label}<Input name={key} autoComplete="off" maxLength={512} /></label>)}
      </fieldset>
      <Button type="submit" size="sm" variant="outline" disabled={pending}>{pending ? 'Checking…' : 'Check availability'}</Button>
    </form>
    <div role="status">{error || (report && <><p>{report.status} · {report.advice}</p>
      <ul>{report.items.map(item => <li key={item.sessionId}>
        {item.host} / {item.name} · {item.status} · {item.reason.replaceAll('_', ' ')} {item.missing.join(', ')}
        {item.unknown?.length ? ' · Unknown ' + item.unknown.join(', ') : ''}
        {item.workerImage && !item.requirements?.image &&
          <span className="break-all"> · Image {item.workerImage} (connector)</span>}
        {Object.entries(item.requirements ?? {}).map(([key, evidence]) => evidence.actual !== null &&
          <span key={key} className="break-all"> · {key}={evidence.actual} ({evidence.source})</span>)}
      </li>)}</ul></>)}</div>
  </details>;
}

function TokenDetails({ token, now, role }: { token: TokenInfo; now: number; role: string }) {
  const state = tokenStatus(token, now);
  const access = token.admin ? 'Administrator' : token.operations ? 'Operations' : token.host ? 'Mac' : token.devices ? 'Device control' : token.write && role !== 'viewer' ? 'Build write' : 'Read only';
  const expiry = token.expires === null ? 'No expiration' : `${state === 'expired' ? 'Expired' : 'Expires'} ${date.format(token.expires * 1000)}`;
  return <div className="min-w-0 flex-1 basis-48">
    <div className="flex flex-wrap items-center gap-2"><strong className="font-medium">{token.name}</strong><Badge>{access}</Badge></div>
    <p className="detail">{token.created && `Created ${date.format(token.created * 1000)} · `}
      <span className={state === 'soon' ? 'text-warning' : state === 'expired' ? 'text-error' : undefined}>{expiry}</span>
    </p>
    {(token.host || token.devices) && <details className="detail">
      <summary className="cursor-pointer">Token ID for device pools</summary>
      <code className="select-all break-all">{token.id}</code>
      {token.devices && !token.host && <p>{role === 'admin'
        ? <>In <a href="#hub" className="underline">Hub → Pools</a>, choose the Macs for this ID. Review the changes before sharing the token.</>
        : 'An administrator can add this ID to a device pool. Keep the token itself private.'}</p>}
    </details>}
    {token.devices && !token.host && state !== 'expired' && role !== 'viewer' && <DeviceReadiness id={token.id} />}
    {token.write && role === 'viewer' && <p className="detail">Build writes are suspended while you’re a Viewer.</p>}
  </div>;
}

export function Tokens({ settings }: { settings: TokenSettings }) {
  const [creating, setCreating] = useState(false);
  const [confirm, setConfirm] = useState<string | null>(null);
  const [pending, setPending] = useState(false);
  const [query, setQuery] = useState('');
  const [filter, setFilter] = useState('');
  const [now, setNow] = useState(() => Date.now() / 1000);
  const trigger = useRef<HTMLButtonElement>(null);
  const heading = useRef<HTMLHeadingElement>(null);
  useEffect(() => {
    const timer = window.setInterval(() => setNow(Date.now() / 1000), 30000);
    return () => clearInterval(timer);
  }, []);
  const [removed, remove] = useState<string[]>([]);
  const container = document.getElementById('token-controls');
  if (!container) return null;
  const items = settings.items.filter(token => !removed.includes(token.id));
  const visible = filterTokens(items, query, filter, now);
  const full = items.length >= 100;
  return createPortal(<section aria-labelledby="tokens-title">
    <div className="flex flex-wrap items-center justify-between gap-2">
      <h2 ref={heading} tabIndex={-1} id="tokens-title">Your tokens <span className="text-secondary">{items.length}</span></h2>
      <Button id="new-token" ref={trigger} aria-expanded={creating} disabled={pending || full} onClick={() => {
        setConfirm(null);
        setCreating(!creating);
      }}><Plus size={14} aria-hidden />New token</Button>
    </div>
    <p className="detail"><a className="underline" href="/cli-login">Sign in a command line</a> with the code in your terminal.</p>
    {full && <p role="status" className="detail">Revoke an old token before creating another.</p>}
    {creating && <CreateToken settings={settings} close={saved => {
      setCreating(false);
      if (saved) { setQuery(''); setFilter(''); }
      else trigger.current?.focus();
    }} />}
    {!!items.length && <div className="mt-4 flex flex-wrap gap-2">
      <SearchField group="tokens" ariaLabel="Find a token" placeholder="Filter by name…" className="basis-44" value={query}
        onChange={value => { setConfirm(null); setQuery(value); }} />
      <Choice ariaLabel="Expiration" options={filters} value={filter} onValueChange={value => { setConfirm(null); setFilter(value); }} />
    </div>}
    <ul aria-label="Tokens">{visible.map(token => <li key={token.id} onKeyDown={event => {
      if (event.key === 'Escape' && confirm === token.id && !pending) {
        setConfirm(null);
        event.currentTarget.querySelector('button')?.focus();
      }
    }}>
      {token.host ? <Monitor size={16} aria-hidden /> : <KeyRound size={16} aria-hidden />}
      <TokenDetails token={token} now={now} role={settings.role} />
      <Button variant="outline" size="sm" disabled={pending || creating} aria-expanded={confirm === token.id}
        aria-label={`${confirm === token.id ? 'Cancel revocation of' : 'Revoke'} ${token.name}`}
        onClick={() => setConfirm(confirm === token.id ? null : token.id)}>{confirm === token.id ? 'Cancel' : 'Revoke…'}</Button>
      {confirm === token.id && <div className="flex basis-full flex-wrap items-center justify-end gap-2">
        <p role="status" className="flex-1 basis-40 text-xs">{token.host ? 'This disconnects the Mac and ends its sessions.' : 'Clients using this token will lose access.'} This cannot be undone.</p>
        <Button variant="outline" size="sm" className="text-error" disabled={pending} onClick={async event => {
          setPending(true);
          try {
            if (await settings.revoke(event.currentTarget, token.id)) {
              setConfirm(null);
              heading.current?.focus();
            }
          } finally { setPending(false); }
        }}>Revoke token</Button>
      </div>}
    </li>)}</ul>
    {!visible.length && !creating && <p className="py-5 text-center text-secondary" role="status">
      {items.length ? 'No matching tokens' : 'Create a token to connect a CLI or a CI job to Fleet.'}
    </p>}
    {settings.role === 'admin' && <FleetTokens key={settings.items.map(token => token.id).join(',')}
      revoked={ids => remove(previous => [...previous, ...ids.filter(id => items.some(token => token.id === id))])} />}
  </section>, container);
}
