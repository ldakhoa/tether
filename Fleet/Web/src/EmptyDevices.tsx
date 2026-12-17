import { Check, Copy, Laptop } from 'lucide-react';
import { useEffect, useState } from 'react';
import { Button } from './components/ui/button.tsx';
import type { EmptyDevicesState } from './emptyDevices.ts';

/** A command to run, with a button that copies it; where the browser refuses, the text is selected for copying. */
export function CopyCommand({ command }: { command: string }) {
  const [state, setState] = useState<'idle' | 'copied' | 'manual'>('idle');
  useEffect(() => {
    if (state !== 'copied') return;
    const timer = window.setTimeout(() => setState('idle'), 2000);
    return () => window.clearTimeout(timer);
  }, [state]);
  return <div className="flex w-full max-w-md flex-col gap-1">
    <div className="flex items-center gap-2 rounded-md border border-border bg-muted px-3 py-2 text-left">
      <code className="min-w-0 flex-1 font-mono text-xs wrap-anywhere select-all">{command}</code>
      <Button variant="outline" size="sm" aria-label={`Copy command: ${command}`} onClick={async () => {
        try {
          await navigator.clipboard.writeText(command);
          setState('copied');
        } catch {
          setState('manual');
        }
      }}>{state === 'copied' ? <Check size={13} aria-hidden /> : <Copy size={13} aria-hidden />}{state === 'copied' ? 'Copied' : 'Copy'}</Button>
    </div>
    <span role="status" className="sr-only">{state === 'copied' ? 'Command copied' : state === 'manual' ? 'Select the command to copy it' : ''}</span>
    {state === 'manual' && <p className="text-xs text-secondary">Select the command above and copy it.</p>}
  </div>;
}

export function EmptyDevices({ state }: { state: EmptyDevicesState }) {
  return <div className="fleet-card flex flex-col items-center gap-3 px-6 py-7 text-center" data-empty={state.kind}>
    <Laptop size={30} strokeWidth={1.45} className="text-secondary" aria-hidden />
    <h2 className="font-semibold">{state.title}</h2>
    <p className="max-w-md text-secondary">{state.text}</p>
    {state.command && <CopyCommand command={state.command} />}
    {state.note && <p className="max-w-md text-xs text-secondary">{state.note}</p>}
  </div>;
}
