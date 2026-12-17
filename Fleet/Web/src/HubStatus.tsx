import { WifiOff } from 'lucide-react';
import { useLayoutEffect } from 'react';
import { createPortal } from 'react-dom';
import { Button } from './components/ui/button.tsx';
import { isNoAnswerMessage } from './hubLink.ts';
import { useHubReachable, useHubRecovered } from './hubHooks.ts';

const slot = document.createElement('div');
slot.id = 'hub-status';
slot.setAttribute('role', 'status');

/** The notes the legacy pages keep for a failed request, which clear when the hub is back. */
const legacyNotes = ['message', 'library-message', 'runs-message', 'comment-message', 'library-feedback'];

function clearLegacyNotes() {
  for (const id of legacyNotes) {
    const note = document.getElementById(id);
    if (!note || !isNoAnswerMessage(note.textContent)) continue;
    note.textContent = '';
    note.classList.remove('failure');
  }
}

/**
 * The one sentence every page shows while the hub does not answer. What is on the page is from the
 * last answer; the actions that need the hub are off until it is back, and the page asks again on
 * its own. Placed first in `main`, so it is a landmark's first content on every page.
 */
export function HubBanner() {
  const reachable = useHubReachable();
  useHubRecovered(clearLegacyNotes);
  useLayoutEffect(() => {
    document.querySelector('main')?.prepend(slot);
    return () => slot.remove();
  }, []);
  if (reachable) return null;
  return createPortal(<div data-hub-banner
    className="mb-4 flex flex-wrap items-center gap-x-3 gap-y-2 rounded-lg border border-warning/40 bg-warning/10 px-3 py-2.5 text-[13px]">
    <WifiOff size={16} className="shrink-0 text-warning" aria-hidden />
    <p className="min-w-0 flex-1 basis-64">
      <strong className="font-semibold">The hub is not answering.</strong>{' '}
      What you see may be out of date, and changes cannot be made until it is back. This page checks again every few seconds.
    </p>
    <CheckNow />
  </div>, slot);
}

function CheckNow() {
  return <Button size="sm" variant="outline" onClick={() => { fetch('/healthz', { cache: 'no-store' }).catch(() => {}); }}>Check Now</Button>;
}
