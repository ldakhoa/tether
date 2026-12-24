import { useEffect, useLayoutEffect, useRef, useState } from 'react';
import { Button } from './components/ui/button.tsx';
import { Input } from './components/ui/input.tsx';
import { ConfirmChange } from './HubPanel.tsx';
import { HubRefusal, message } from './hubRequest.ts';
import { canHandOver, handOver, type Booking } from './bookingActions.ts';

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

// The page is keyed by member. A transient read failure or a disappearing
// row must not discard the only copy of a successful handover.
export function useHandover(reload: () => void, error?: Error) {
  const [receipt, show] = useState<Receipt>();
  const [notice, report] = useState<{ text: string; failed?: boolean }>();
  const generation = useRef(0);
  const refused = error instanceof HubRefusal && [401, 403].includes(error.status);
  useEffect(() => {
    function forget() {
      generation.current++;
      show(undefined);
      report(undefined);
    }
    if (refused) forget();
    window.addEventListener('pagehide', forget);
    return () => window.removeEventListener('pagehide', forget);
  }, [refused]);
  async function submit(row: Booking, action: Action, trigger: HTMLElement) {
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
  const feedback = !refused && <>
    {receipt && <HandoverResult {...receipt} close={() => show(undefined)} />}
    {notice && <p className="p-2 wrap-anywhere" role={notice.failed ? 'alert' : 'status'}>{notice.text}</p>}
  </>;
  return { submit, feedback };
}

export function Handover({ row, submit }: {
  row: Booking; submit: ReturnType<typeof useHandover>['submit'];
}) {
  const [review, choose] = useState<{ choice: Action; trigger: HTMLElement }>();
  const choice = review?.choice;
  const name = row.label || row.booking;
  const issue = row.handover ? 'Replace handover…' : 'Hand over…';
  const details = [row.memberName, row.tokenName ?? row.token, row.booking, row.model ?? row.device ?? 'Any device', row.macName ?? 'Any Mac'];
  return <>
    {row.handover && <span className="text-xs">Handover · {row.handover}</span>}
    {canHandOver(row) && <Button variant="outline" hub aria-haspopup="dialog" aria-label={issue + ' ' + name}
      onClick={event => choose({ choice: 'issue', trigger: event.currentTarget })}>{issue}</Button>}
    {row.token && row.handover && <Button variant="outline" hub aria-haspopup="dialog"
      aria-label={'Revoke handover… ' + name} onClick={event => choose({ choice: 'revoke', trigger: event.currentTarget })}>Revoke handover…</Button>}
    {review && <ConfirmChange title={choice === 'issue' ? 'Hand over this booking?' : 'Revoke this handover?'}
      action={choice === 'issue' ? 'Create one-time secret' : 'Revoke handover'} close={() => choose(undefined)}
      disabled={choice === 'issue' ? !canHandOver(row) : !row.handover} confirm={() => submit(row, review.choice, review.trigger)}>
      <p>{details.filter(Boolean).join(' · ')}</p>
      <p>{choice === 'issue'
        ? 'This replaces any earlier secret. The first holder to connect gets this booking. The recipient has no file or port access.'
        : 'The secret stops working. If the recipient has connected, their work and the booking end immediately. A disposable device is deleted.'}</p>
    </ConfirmChange>}
  </>;
}
