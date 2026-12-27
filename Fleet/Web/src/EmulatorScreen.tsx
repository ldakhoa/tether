import { useLayoutEffect, useRef, useState } from 'react';
import { Button } from './components/ui/button.tsx';
import { Input } from './components/ui/input.tsx';
import { display, screenPath } from './emulatorScreen.ts';
import type { Receipt } from './newBooking.ts';

export function OpenEmulator({ id, token, row }: { id: string; token: string; row: Receipt }) {
  const [opened, open] = useState<string>();
  const dialog = useRef<HTMLDialogElement>(null);
  const canvas = useRef<HTMLCanvasElement>(null);
  const link = useRef<ReturnType<typeof display> | undefined>(undefined);
  const [message, status] = useState('');
  const path = screenPath(id, token, row);
  useLayoutEffect(() => {
    if (!opened) return;
    const sheet = dialog.current!;
    sheet.showModal();
    status('Starting the emulator…');
    // The reservation can only be taken once. Skip a mount that is immediately undone.
    const timer = window.setTimeout(() => {
      link.current = display(canvas.current!, opened, status);
    }, 0);
    return () => {
      clearTimeout(timer);
      link.current?.close();
      link.current = undefined;
      sheet.close();
    };
  }, [opened]);
  if (!opened) return path && <Button hub variant="outline" aria-haspopup="dialog"
    onClick={() => open(path)}>Open emulator</Button>;
  return <dialog ref={dialog} aria-label="Android emulator" onCancel={event => {
    event.preventDefault();
    open(undefined);
  }} className="max-h-[96dvh] w-fit max-w-[96vw] overflow-auto border border-border p-3 text-foreground">
    <div className="grid justify-items-center gap-2">
      <div className="flex w-full items-center justify-between gap-4">
        <h2 className="font-semibold">Android emulator</h2>
        <Button variant="outline" onClick={() => open(undefined)}>Close</Button>
      </div>
      {message && <p role="status" className="max-w-xs wrap-anywhere">{message}</p>}
      <canvas ref={canvas} width="1" height="1" className="max-h-[64dvh] max-w-[88vw] touch-none"
        aria-label="Emulator screen. Tap or drag to control it." />
      <div className="flex gap-2">
        {['back', 'home'].map(button => <Button key={button} variant="outline"
          onClick={() => link.current?.send({ type: 'button', button })}>{button === 'home' ? 'Home' : 'Back'}</Button>)}
      </div>
      <form className="flex w-full gap-2" onSubmit={event => {
        event.preventDefault();
        const form = event.currentTarget;
        link.current?.send({ type: 'text', text: new FormData(form).get('text') });
        form.reset();
      }}>
        <Input aria-label="Text to type" name="text" required maxLength={4096} autoComplete="off" placeholder="Type on device" />
        <Button type="submit" variant="outline">Send</Button>
      </form>
      <p className="text-xs text-secondary">Closing the screen ends this booking.</p>
    </div>
  </dialog>;
}
