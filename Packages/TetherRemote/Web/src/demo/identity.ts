// Who the demo's host is, and the browser it has "paired" with: made-up values that the page keeps
// in its (in-memory) storage as if this browser had paired with a Mac called Demo Mac.

export const HOST_ID = '00000000-0000-0000-0000-00000000B001';
export const HOST_NAME = 'Demo Mac';
/** The made-up key the page remembers for the demo host: 32 bytes counting up from 1. */
export const HOST_PUBLIC_KEY = Uint8Array.from({ length: 32 }, (_, index) => index + 1);
/** The browser's own made-up identity. */
export const CLIENT_ID = '00000000-0000-0000-0000-00000000C001';
export const CLIENT_NAME = 'This browser';
/**
 * The device the demo opens on: the iPhone Duo, whose fold and second screen show the most. Kept
 * here, not read from `screens.ts`, so the page starts without loading the devices' drawings.
 */
export const SELECTED_DEVICE_ID = '00000000-0000-0000-0000-00000000A002';
/** The iPhone, which the demo opens on instead when it shows the Unlock keypad (`unlock.ts`). */
export const IPHONE_ID = '00000000-0000-0000-0000-00000000A001';
