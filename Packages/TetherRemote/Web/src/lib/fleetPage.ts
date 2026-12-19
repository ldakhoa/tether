// What a page served by a fleet hub (under `/h/<mac>/`) says and offers around the device: the
// way back to the fleet's Devices, what it says when a session ended on purpose, when the person
// is signed out, or when a link no longer leads anywhere, and how much of the window the
// inspector may take before the person has chosen. Plain data and sentences, so it runs under
// Node; `App.tsx` draws it.

import type { ConnectionState, StageMessage } from '../types.ts';
import { deviceWindowURL } from './deviceLink.ts';
import type { SessionTarget } from './deviceLink.ts';

/** The fleet's list of Devices, which the hub serves at its root. */
export const FLEET_DEVICES_URL = '/#macs';
/** Where a person signs in to the fleet. */
export const FLEET_SIGN_IN_URL = '/account';

export type PageLink = NonNullable<StageMessage['link']>;

export const DEVICES_LINK: PageLink = { label: 'Back to Devices', href: FLEET_DEVICES_URL };
export const SIGN_IN_LINK: PageLink = { label: 'Sign In', href: FLEET_SIGN_IN_URL };

/**
 * The link to sign in from `page` (a path on the hub, with its query), which the hub returns the
 * person to once they have signed in. The hub ignores anything that is not a page of its own.
 */
export function signInLinkFrom(page: string): PageLink {
  return { label: SIGN_IN_LINK.label, href: `${FLEET_SIGN_IN_URL}?next=${encodeURIComponent(page)}` };
}

/** A phone on its side. A short window on a computer has the width, and a mouse, for the usual layout. */
export const SHORT_WINDOW = '(max-height: 500px) and (pointer: coarse)';
/**
 * The windows where the device screen is the main content: a phone held upright (narrow) or on its
 * side (short). Here the inspector starts closed, and the sidebar opens over the picture.
 */
export const SMALL_WINDOW = `(max-width: 699px), ${SHORT_WINDOW}`;

/**
 * Whether the inspector is open: as the person left it (`true` or `false` as stored), and where
 * they never chose, open on a roomy window and closed on a small one.
 */
export function toolsOpenByDefault(stored: string | null, smallWindow: boolean): boolean {
  if (stored === 'true') return true;
  if (stored === 'false') return false;
  return !smallWindow;
}

/** What the stage says over a device whose session its own person ended. Not a failure. */
export function sessionEndedCover(deviceName: string): Pick<StageMessage, 'title' | 'text'> {
  return { title: 'Session Ended', text: `You ended your session on ${deviceName}.` };
}

/**
 * What the stage says under a fleet while no device is chosen. The Mac's own page asks to connect a
 * device there; a person at a fleet page has no Mac to plug one into, so it asks them to choose.
 */
export const FLEET_CHOOSE_DEVICE: Pick<StageMessage, 'title' | 'text'> = {
  title: 'Choose a Device',
  text: 'Choose a device in the sidebar to start a session on it.',
};

/** What the stage says under a fleet when the Mac lists no device at all. */
export const FLEET_NO_DEVICES: Pick<StageMessage, 'title' | 'text'> = {
  title: 'No Devices',
  text: 'This Mac lists no simulators, emulators or devices right now. They appear here when it does.',
};

/** The name of the status beside the frame rate once the person ended the session themselves. */
export const SESSION_ENDED_LABEL = 'Session Ended';

/**
 * What the stage says instead of a picture when the connection cannot be made and the fleet knows
 * why. Null for every other state, which the page words as it does on a Mac's own address.
 */
export function fleetConnectionCover(state: ConnectionState, page?: string): Pick<StageMessage, 'title' | 'text' | 'link'> | null {
  switch (state.name) {
    case 'signedOut':
      return { title: 'You’re Signed Out', text: state.message, link: page ? signInLinkFrom(page) : SIGN_IN_LINK };
    case 'unavailable':
      return { title: 'No Longer Available', text: state.message, link: DEVICES_LINK };
    default:
      return null;
  }
}

/**
 * What the stage says over a session link that could not be opened. Only a session that is over
 * leads to its device, which starts a new one; an incomplete link or a version that cannot resume
 * a session leads to the fleet's Devices.
 */
export function resumeFailedCover(
  state: ConnectionState, pageAddress: string, target: SessionTarget | 'invalid',
): Pick<StageMessage, 'title' | 'text' | 'link'> {
  return state.sessionEnded
    ? { title: 'Session Ended', text: state.message, link: deviceAgainLink(pageAddress, target) }
    : { title: 'Can’t Open Session', text: state.message, link: DEVICES_LINK };
}

/**
 * Where an ended or unknown session leads: the device, which starts a new session when it is free.
 * The fleet's Devices when the link names no device.
 */
export function deviceAgainLink(pageAddress: string, target: SessionTarget | 'invalid' | null): PageLink {
  if (!target || target === 'invalid') return DEVICES_LINK;
  return { label: 'Open Device', href: deviceWindowURL(pageAddress, target.deviceId) };
}
