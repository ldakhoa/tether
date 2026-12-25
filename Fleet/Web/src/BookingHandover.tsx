import { useEffect, useLayoutEffect, useRef, useState } from 'react';
import { Button } from './components/ui/button.tsx';
import { Input } from './components/ui/input.tsx';
import { ConfirmChange } from './HubPanel.tsx';
import { HubRefusal, message } from './hubRequest.ts';
<<<<<<< 85f6a7c4950b844335df47b8aba885619bb3e140
import { canHandOver, handOver, reviewedBooking, type Booking, type Orders } from './bookingActions.ts';
=======
import { canHandOver, handOver, type Booking, type MyBooking } from './bookingActions.ts';
>>>>>>> 1c9da16c2

type Receipt = { secret: string; trigger: HTMLElement };

function HandoverResult({ secret, trigger, close }: Receipt & { close: () => void }) {
  const dialog = useRef<HTMLDialogElement>(null);
  useLayoutEffect(() => {
    const sheet = dialog.current!;
    sheet.showModal();
    return () => sheet.close();
  }, []);
  function finish() {
    dialog.current?.close();
    close();
    if (trigger.isConnected && !trigger.matches(':disabled')) trigger.focus();
    else document.querySelector<HTMLElement>('.fleet-page-header h1[tabindex]')?.focus();
  }
  return <dialog ref={dialog} aria-labelledby="handover-result" onCancel={event => { event.preventDefault(); finish(); }}
    className="w-[min(430px,92vw)] border border-border p-5 text-foreground wrap-anywhere">
    <h2 id="handover-result" className="font-semibold">Booking handover</h2>
    <p className="my-3">Give this secret privately to the intended recipient. Anyone with it can take the booking.
      You will only see it here once.</p>
    <Input readOnly aria-label="Booking secret" value={secret} autoComplete="off" className="font-mono"
      onFocus={event => event.target.select()} />
    <div className="mt-4 flex justify-end"><Button onClick={finish}>Done</Button></div>
  </dialog>;
}

type Action = 'issue' | 'revoke';
type Review = { row: Booking; choice: Action; trigger: HTMLElement };

// The page is keyed by member. A transient read failure or a disappearing
// row must not discard the only copy of a successful handover.
export function useHandover(reload: () => void, orders?: Orders, error?: Error) {
  const [review, choose] = useState<Review>();
  const [receipt, show] = useState<Receipt>();
  const [notice, report] = useState<{ text: string; failed?: boolean }>();
  const generation = useRef(0);
  const refused = error instanceof HubRefusal && [401, 403].includes(error.status);
  useEffect(() => {
    function forget() {
      generation.current++;
      choose(undefined);
      show(undefined);
      report(undefined);
    }
    if (refused) forget();
    window.addEventListener('pagehide', forget);
    return () => window.removeEventListener('pagehide', forget);
  }, [refused]);
  async function submit(row: Booking | MyBooking, action: Action, trigger: HTMLElement) {
    const request = ++generation.current;
    report(undefined);
    try {
      const result = await handOver(row, action);
      if (request !== generation.current) return;
      if (result.secret) show({ secret: result.secret, trigger });
      else report({ text: 'Handover revoked · ' + result.status });
    } catch (error) {
      if (request !== generation.current) return;
      report({ text: message(error), failed: true });
    }
    reload();
  }
  function closeReview() {
    choose(undefined);
    if (!review?.trigger.isConnected) queueMicrotask(() => {
      if (document.activeElement === document.body) document.querySelector<HTMLElement>('.fleet-page-header h1[tabindex]')?.focus();
    });
  }
  const feedback = !refused && <>
    {review && <HandoverReview review={review} current={reviewedBooking(review.row, orders)}
      close={closeReview} confirm={submit} />}
    {receipt && <HandoverResult {...receipt} close={() => show(undefined)} />}
    {notice && <p className="p-2 wrap-anywhere" role={notice.failed ? 'alert' : 'status'}>{notice.text}</p>}
  </>;
  return { choose, feedback };
}

<<<<<<< 85f6a7c4950b844335df47b8aba885619bb3e140
export function Handover({ row, choose }: { row: Booking; choose: (review: Review) => void }) {
  const name = row.label || row.booking;
  const issue = row.handover ? 'Replace handover…' : 'Hand over…';
=======
export function Handover({ row, submit }: {
  row: Booking | MyBooking; submit: ReturnType<typeof useHandover>['submit'];
}) {
  const [review, choose] = useState<{ choice: Action; trigger: HTMLElement }>();
  const choice = review?.choice;
  const name = row.label || ('requestId' in row ? row.requestId : row.booking);
  const issue = row.handover ? 'Replace handover…' : 'Hand over…';
  const details = 'requestId' in row
    ? [row.token.name, row.requestId, row.device?.name, row.device?.host]
    : [row.memberName, row.tokenName ?? row.token, row.booking, row.model ?? row.device ?? 'Any device', row.macName ?? 'Any Mac'];
>>>>>>> 1c9da16c2
  return <>
    {row.handover && <span className="text-xs">Handover · {row.handover}</span>}
    {canHandOver(row) && <Button variant="outline" hub aria-haspopup="dialog" aria-label={issue + ' ' + name}
      onClick={event => choose({ row, choice: 'issue', trigger: event.currentTarget })}>{issue}</Button>}
    {row.token && row.handover && <Button variant="outline" hub aria-haspopup="dialog"
      aria-label={'Revoke handover… ' + name} onClick={event => choose({ row, choice: 'revoke', trigger: event.currentTarget })}>Revoke handover…</Button>}
  </>;
}

function HandoverReview({ review, current, close, confirm }: {
  review: Review; current?: Booking; close: () => void;
  confirm: (row: Booking, action: Action, trigger: HTMLElement) => Promise<void>;
}) {
  const { row, choice, trigger } = review;
  const details = [row.memberName, row.tokenName ?? row.token, row.booking, row.model ?? row.device ?? 'Any device', row.macName ?? 'Any Mac'];
  const issuing = choice === 'issue';
  const changed = !current || current.handover !== row.handover || current.status !== row.status;
  return <ConfirmChange title={issuing ? 'Hand over this booking?' : 'Revoke this handover?'}
    action={issuing ? 'Create one-time secret' : 'Revoke handover'} close={close}
    disabled={changed} confirm={async () => {
      if (changed) return;
      await confirm(current, choice, trigger);
    }}>
    <p>{details.filter(Boolean).join(' · ')}</p>
    {changed ? <p role="alert">This booking has changed. Go back and review its current status before continuing.</p>
      : <p>{issuing
        ? 'This replaces any earlier secret. The first holder to connect gets this booking. The recipient has no file or port access.'
        : 'The secret stops working. If the recipient has connected, their work and the booking end immediately. A disposable device is deleted.'}</p>}
  </ConfirmChange>;
}
