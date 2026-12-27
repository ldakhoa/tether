import { OpenEmulator } from './EmulatorScreen.tsx';
import { CopyCommand } from './EmptyDevices.tsx';
import { useEffect, useState, useSyncExternalStore } from 'react';
import { Button } from './components/ui/button.tsx';
import { Input } from './components/ui/input.tsx';
import { NativeSelect } from './components/ui/native-select.tsx';
import { ConfirmChange, HubPanel, useHubRead } from './HubPanel.tsx';
import { HubRefusal, message } from './hubRequest.ts';
import {
  attachCommand, awaitingTerminal, bookingID, bookingRole, checkedBookings, nextRead, receiptMessage, reservation,
  submission, submitBooking, subscribeBookings, tierFeatures, usableTokens, type BookingAccount, type BookingRequest, type BookingStats,
  type DeviceToken, type Receipt, type Submission,
} from './newBooking.ts';

function Figures({ tokenId, refresh }: { tokenId: string; refresh: number }) {
  const read = useHubRead<BookingStats>('/api/account/booking-stats?' + new URLSearchParams({ tokenId }), refresh);
  return <HubPanel read={read} label="booking figures">{data => <>
    {!data.items.length ? <p>No bookings with a chosen device in the past hour.</p> :
      <ul className="divide-y divide-separator">
        {data.items.map(row => <li key={row.sessionId + '/' + row.revision} className="py-2">
          <p>Device <code>{row.sessionId}</code> · Revision <code>{row.revision}</code></p>
          <p>{row.attempts} attempts · {Object.entries(row.statuses).map(([state, n]) => n + ' ' + state).join(' · ')}</p>
          <p>{row.queueMs.last == null ? 'No queue time recorded' : 'Last wait ' + row.queueMs.last + ' ms'}
            {row.queueMs.p50 != null && ' · Median ' + row.queueMs.p50 + ' ms · p90 ' + row.queueMs.p90 + ' ms'}
            {row.grantPercent != null && ' · Ready ' + row.grantPercent + '%'}</p>
        </li>)}
      </ul>}
    <p className="text-xs text-secondary">In memory since the last restart, up to one hour. Percentiles need {data.minimumSamples} samples.</p>
  </>}</HubPanel>;
}

type Last = { id: string; tokenId: string };

function Follow({ last, refresh }: { last: Last; refresh: number }) {
  const path = '/api/account/bookings/' + last.id + '?' + new URLSearchParams({ tokenId: last.tokenId });
  const read = useHubRead<Receipt>(path, refresh, nextRead);
  return <section className="grid gap-2 p-2 wrap-anywhere">
    <h3 className="font-medium">Last booking · {last.id}</h3>
    <HubPanel read={read} label="your booking receipt">{row => <>
      <p role="status">{receiptMessage(row)}</p>
      <OpenEmulator key={last.id} id={last.id} token={last.tokenId} row={row} />
      {awaitingTerminal(row.status) && !row.handover && <CopyCommand command={attachCommand(last.id)!} />}
    </>}</HubPanel>
  </section>;
}

interface Controls {
  owner: string;
  refresh: number;
  result?: Submission;
}

function Requirements({ android, saved }: { android: boolean; saved: boolean }) {
  const [tier, change] = useState('');
  return <details className="min-w-0">
    <summary className="cursor-pointer font-medium">Device requirements</summary>
    <div className="mt-2 grid min-w-0 gap-2">
      <label>Tags and traits<Input name="require" maxLength={512} placeholder="tag=nightly,form=phone" /></label>
      <label>Required capabilities<Input name="capabilities" maxLength={512} placeholder="touch,keyboard" /></label>
      {android && <label>Android image tag<Input name="imageTag" maxLength={64} placeholder="google_apis" /></label>}
      <label>Service tier<NativeSelect name="tier" value={tier} onChange={event => change(event.target.value)}>
        <option value="">Any tier</option><option value="stock">Stock</option>
        <option value="lean">Lean</option><option value="slim">Slim</option>
      </NativeSelect></label>
      {saved && tier && <p>A saved device must already be running in this tier. Its features cannot be changed.</p>}
      {!saved && (tier === 'lean' || tier === 'slim') && <>
        {!android && <label>Feature override<NativeSelect name="mode">
          <option value="keep">Keep enabled</option><option value="except">Turn off</option>
        </NativeSelect></label>}
        <fieldset key={android ? 'android' : 'ios'} className="min-w-0">
          <legend>{android ? 'Keep enabled (optional)' : 'Features to override (optional)'}</legend>
          <div className="grid grid-cols-[repeat(auto-fit,minmax(min(100%,9rem),1fr))] gap-x-2">
            {tierFeatures(android).map(feature => <label key={feature} className="flex items-center gap-2">
              <input type="checkbox" name="features" value={feature} /> {feature}
            </label>)}
          </div>
        </fieldset>
      </>}
      <p className="text-xs text-secondary">Every requirement must match. This does not grant new permissions.</p>
    </div>
  </details>;
}

function Form({ owner, tokens, refresh, result, offline }: Controls & { tokens: DeviceToken[]; offline: boolean }) {
  const unknown = result?.state === 'unknown' ? result.request : undefined;
  const [chosen, choose] = useState(tokens[0]?.id ?? '');
  const [create, allow] = useState(true);
  const [saved, setSaved] = useState(false);
  const [platform, setPlatform] = useState('ios');
  const [review, show] = useState<BookingRequest>();
  const [error, fail] = useState('');
  const [figures, toggle] = useState(false);
  const selected = unknown?.token.id || chosen;
  const token = tokens.find(t => t.id === selected) ?? (!selected ? tokens[0] : undefined);
  useEffect(() => {
    if (review && review.token.id !== token?.id) show(undefined);
  }, [review, token?.id]);
  const sending = result?.state === 'sending';
  const stale = result?.state === 'stale';
  if (!offline && !tokens.length && !unknown && !stale && !sending) return <p>To reserve a device, <a className="underline" href="/account#tokens">create a device control token</a> first.</p>;
  return <div className="@container grid min-w-0 max-w-3xl gap-3 py-4">
    <label className="grid gap-1">Device token<NativeSelect disabled={offline || !!unknown || stale || sending} value={token?.id ?? ''} onChange={event => choose(event.target.value)}>
      {!token && <option value="" disabled>{offline ? 'Reconnect to check your token' : 'Choose an active token'}</option>}
      {tokens.map(t => <option value={t.id} key={t.id}>{t.name} · {t.id}</option>)}
    </NativeSelect></label>
    {token && <details onToggle={event => toggle(event.currentTarget.open)}>
      <summary className="text-xs text-secondary hover:text-foreground">Booking outcomes and waits · Last hour</summary>
      {figures && <Figures tokenId={token.id} refresh={refresh} />}
    </details>}
    <form className="grid gap-3" onSubmit={event => {
      event.preventDefault();
      if (!token || stale || sending) return;
      if (unknown) { show(unknown); return; }
      fail('');
      try { show({ id: bookingID(), token: { id: token.id, name: token.name }, body: reservation(new FormData(event.currentTarget), token) }); }
      catch (error) { fail(message(error)); }
    }}>
      <fieldset disabled={sending || stale || !!unknown} className="grid min-w-0 gap-3 border-t border-separator pt-4">
        <label><input type="checkbox" name="saved" checked={saved} onChange={event => setSaved(event.target.checked)} /> Start from a saved device</label>
        {saved && <label>Saved device<Input name="baseline" required maxLength={59} placeholder="store or store@3" />
          <span className="text-xs text-secondary">See Find a device → Saved devices. Without a version, the newest matching version is used.</span>
        </label>}
        <div className="grid gap-3 @md:grid-cols-2 [&>label]:grid [&>label]:min-w-0 [&>label]:gap-1">
          <label>Platform<NativeSelect name="platform" value={platform} onChange={event => setPlatform(event.target.value)}>
            <option value="ios">iOS</option><option value="android">Android</option>
          </NativeSelect></label>
          <label>Device name<Input name="device" required={!saved} maxLength={100}
            placeholder={saved ? 'Any matching model' : platform === 'ios' ? 'iPhone 17 Pro' : 'Pixel 9'} /></label>
          <label>OS version<Input name="os" placeholder="Any" /></label>
          <label>Pool<Input name="pool" placeholder="Any permitted pool" /></label>
        </div>
        <Requirements android={platform === 'android'} saved={saved} />
        <div className="grid gap-3 border-t border-separator pt-4 @md:grid-cols-2 [&>label]:grid [&>label]:min-w-0 [&>label]:gap-1">
          <label>Hold time (seconds)<Input name="leaseSeconds" type="number" min={1} required defaultValue={600} /></label>
          <label>Maximum after renewal (seconds)<Input name="maxLeaseSeconds" type="number" min={1} placeholder="No extension" /></label>
          <label>Queue time (seconds)<Input name="waitSeconds" type="number" min={0} required defaultValue={120} /></label>
          <label>Label<Input name="label" maxLength={80} placeholder="Optional" /></label>
        </div>
        <div className="grid gap-2 pt-1 [&>label]:flex [&>label]:items-start [&>label]:gap-2 [&_input]:mt-0.5">
          {!saved && <label><input type="checkbox" name="create" checked={create} onChange={event => allow(event.target.checked)} /> Create a disposable device when none is free</label>}
          {!saved && create && <label><input type="checkbox" name="allowDownload" />
            <span>Allow installation of the exact OS version if needed
              <span className="detail block">Installation counts against the queue time. Allow a longer wait for downloads.</span>
            </span>
          </label>}
          <label><input type="checkbox" name="discard" /> Require deletion after use and keep no session content</label>
        </div>
        {platform === 'android' && <p className="detail">For browser control, require <code>screen</code> under Device requirements and choose a Linux or WSL 2 pool. Select Open emulator when reserved.</p>}
        <p className="detail">For terminal access, copy the command during review. Run it as soon as the hub accepts the request. It connects when the device is ready.</p>
      </fieldset>
      {error && <p className="text-error" role="alert">{error}</p>}
      {!review && result?.state === 'refused' && <p role="alert" className="text-error">{result.error}</p>}
      {sending && <p role="status">Submitting booking…</p>}
      <Button hub variant="outline" type="submit" className="justify-self-start" formNoValidate={!!unknown}
        disabled={!token || sending || stale}>{unknown ? 'Review same request' : 'Review booking…'}</Button>
      {(unknown || stale) && <div role="alert">
        {unknown && <p>The result of {unknown.id} is unknown. Retry the same request with {unknown.token.name} to avoid booking twice.</p>}
        {stale && <p>The result of {result.request.id} is unknown and the ID is too old to retry. Check My bookings and your clock before starting a new request.</p>}
        <Button variant="outline" onClick={() => checkedBookings(owner)}>I checked my bookings</Button>
      </div>}
    </form>
    {review && review.token.id === token?.id && <ConfirmChange title="Reserve a virtual device?" action="Reserve device" destructive={false}
      close={() => show(undefined)} confirm={() => submitBooking(owner, review)}>
      <p>{review.token.name} · {review.body.device || 'Any matching model'} · {review.body.platform} {review.body.os} · {review.body.pool || 'Any permitted pool'}</p>
      {review.body.baseline && <p>Saved device · {review.body.baseline}</p>}
      {review.body.require && <p>Tags and traits · {review.body.require}</p>}
      {review.body.capabilities && <p>Capabilities · {review.body.capabilities}</p>}
      {review.body.imageTag && <p>Android image · {review.body.imageTag}</p>}
      {review.body.serviceTier && <p>Service tier · {review.body.serviceTier.name}
        {review.body.serviceTier.keep && ' · Keep ' + review.body.serviceTier.keep.join(', ')}
        {review.body.serviceTier.except && ' · Turn off ' + review.body.serviceTier.except.join(', ')}</p>}
      <p>Wait up to {review.body.waitSeconds}s, then hold for {review.body.leaseSeconds}s.
        {review.body.maxLeaseSeconds && ' Renewable up to ' + review.body.maxLeaseSeconds + 's total.'} {review.body.label}</p>
      {review.body.create && <p>A new device may be created and deleted after your hold.</p>}
      {review.body.retention && <p>Only a disposable device qualifies. Live sharing and recordings are disabled. The hub counts the booking and reports whether deletion was confirmed.</p>}
      {review.body.allowDownload && <p>The Mac may download and install this system during the queue wait. Cancelling the booking will not stop the installation.</p>}
      {review.body.platform === 'android' && !review.body.retention && <p>On a Linux or WSL 2 worker offering its screen, choose Open emulator within 15 seconds of reservation.</p>}
      <p>For terminal access, copy now. Run with this token as soon as the hub accepts your request. The command waits for the device. There are 15 seconds to connect once reserved.</p>
      <CopyCommand command={attachCommand(review.id)!} />
    </ConfirmChange>}
  </div>;
}

function BookingControls(props: Controls) {
  const account = useHubRead<BookingAccount>('/api/account', props.refresh);
  const { value, error } = account.result ?? {};
  // A temporary read failure keeps the draft mounted without passing it any token data.
  const [lastRole, remember] = useState<string>();
  const unavailable = !!error && (!(error instanceof HubRefusal) || error.status >= 500);
  const role = bookingRole(value, props.owner);
  useEffect(() => { if (!unavailable) remember(role); }, [unavailable, role]);
  const current = unavailable ? lastRole : role;
  return <>
    {!role && <HubPanel read={account} label="device tokens">{() =>
      <p role="alert">Sign in with device control access to book a device.</p>}
    </HubPanel>}
    {current && <Form key={current} {...props} offline={unavailable} tokens={usableTokens(value?.tokens ?? [], Date.now() / 1000)} />}
  </>;
}

export function NewBooking({ owner, refresh, reload }: Controls & { reload: () => void }) {
  const result = useSyncExternalStore(subscribeBookings, () => submission(owner));
  const [open, toggle] = useState(() => !!result && result.state !== 'accepted');
  useEffect(() => {
    if (result && result.state !== 'sending') reload();
  }, [result, reload]);
  return <>
    <details open={open} className="my-2 border-b border-border p-2 wrap-anywhere" onToggle={event => toggle(event.currentTarget.open)}>
      <summary className="cursor-pointer font-medium">Book a device</summary>
      {open && <BookingControls owner={owner} refresh={refresh} result={result} />}
    </details>
    {result?.state === 'accepted' && <Follow last={result} refresh={refresh} />}
    <details className="border-b border-border p-2 wrap-anywhere">
      <summary className="cursor-pointer font-medium">Lend and borrow in a terminal</summary>
      <div className="mt-3 grid max-w-prose gap-2 text-xs">
        <p>Run <code>tether lend</code> on the Mac offering devices. Review the proposed services before accepting.</p>
        <p>On that Mac, or from a terminal signed in to this hub with a device token, run <code>tether borrow "iPhone 17 Pro"</code> with the model you need.
          Keep the terminal open while you wait. A free device comes first. If none is free, the Mac makes one when it has room.</p>
        <p>Run <code>tether return</code> when finished. A device made for you is deleted when you return it.</p>
      </div>
    </details>
  </>;
}
