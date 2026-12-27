import { useState } from 'react';
import { openBooking } from '../../../Packages/TetherWebShared/bookingPage.ts';
import { Button } from './components/ui/button.tsx';
import { screenPath } from './emulatorScreen.ts';
import type { Receipt } from './newBooking.ts';

export function OpenEmulator({ id, token, row }: { id: string; token: string; row: Receipt }) {
  const [failed, fail] = useState(false);
  const path = screenPath(id, token, row);
  if (!path) return null;
  return <>
    <Button hub variant="outline" onClick={() => {
      try {
        const reference = crypto.getRandomValues(new Uint32Array(4)).join('-');
        location.assign(openBooking(sessionStorage, path, reference));
      } catch { fail(true); }
    }}>Open emulator</Button>
    {failed && <p role="alert">Allow session storage in this browser to open the emulator.</p>}
  </>;
}
