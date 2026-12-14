// How the page reaches the host: everything it assumes about the server that serves it, in one
// place. The server side is `WebClientServer` and `RemoteControlServer` in TetherRemoteHost.

export interface HostConfig {
  hostId: string;
  hostName: string;
  versions: { min: number; max: number };
  /**
   * Whether a fleet hub serves the page: then the page and Tether on the Mac come from different
   * places and can be updated apart. The hub sets it in the `config.json` it passes on.
   */
  fleetHub: boolean;
  /**
   * What this browser files the Mac's pairing, canvas and other state under. On Tether's own
   * address it is the host id. Under a fleet hub every Mac shares the hub's origin, and a Mac
   * states its own host id, so a Mac could name another Mac's: there the page's folder on the
   * hub, which the hub routes to that Mac alone, comes first (`/h/studio-mac/<host id>`).
   */
  storageKey: string;
}

/** The largest WebSocket message the host accepts. */
export const MAX_MESSAGE_BYTES = 1024 * 1024;

/** How long a connection may take from opening the socket to an established session. */
export const HANDSHAKE_TIMEOUT_MS = 15_000;

/** What the page says when it is not in a secure context. */
export const INSECURE_CONTEXT_MESSAGE = 'Open this page through localhost or https. Browsers show '
  + 'the device’s screen only on secure pages: on this Mac use the address Tether opens; from '
  + 'another device on the same network turn on Allow on This Network in Tether’s Settings ▸ '
  + 'Remote and open the https address it shows; from farther away use an SSH forward (then '
  + 'http://localhost:<port>/) or an HTTPS proxy whose name is listed there.';

/**
 * The address the page's own relative addresses resolve against: its base URI, or its host's
 * root where there is no document (as in the tests under Node).
 */
function pageAddress(): string {
  const base = (globalThis as { document?: { baseURI?: unknown } }).document?.baseURI;
  if (typeof base === 'string' && base !== '') return base;
  return typeof location.href === 'string' ? location.href : `${location.protocol}//${location.host}/`;
}

/** Why the page cannot reach Tether, in the words of the server that answered in its place. */
export class HostUnreachable extends Error {}

/**
 * Reads `config.json` beside the page: `/config.json` when the page is served at the root, and
 * `/h/<id>/config.json` when a fleet hub serves it under `/h/<id>/`.
 */
export async function loadConfig(page: string = pageAddress()): Promise<HostConfig> {
  const response = await fetch(new URL('config.json', page), { cache: 'no-store' });
  if (!response.ok) {
    // A fleet hub says why in a sentence, such as that the Mac is not connected to it now.
    const said = await response.json().then((body: { error?: unknown }) => body?.error, () => undefined);
    if (typeof said === 'string' && said.trim() !== '') throw new HostUnreachable(said.trim());
    throw new Error(`The page could not read its settings (HTTP ${response.status}).`);
  }
  const config = (await response.json()) as Partial<HostConfig>;
  if (typeof config.hostId !== 'string' || config.hostId === '') {
    throw new Error('Tether is not ready for browsers yet.');
  }
  const fleetHub = config.fleetHub === true;
  return {
    hostId: config.hostId,
    hostName: typeof config.hostName === 'string' ? config.hostName : 'Tether',
    versions: config.versions ?? { min: 1, max: 1 },
    fleetHub,
    storageKey: fleetHub ? `${new URL('./', page).pathname}${config.hostId}` : config.hostId,
  };
}

/**
 * The protocol's WebSocket address: `ws` beside the page (`/ws` at the root, `/h/<id>/ws` under
 * a fleet hub) on the page's own host and port, `wss:` when the page came over https (Tether's
 * own on the local network, or a proxy in front of it) and `ws:` otherwise.
 */
export function webSocketURL(page: string = pageAddress()): string {
  const address = new URL('ws', page);
  address.protocol = address.protocol === 'https:' ? 'wss:' : 'ws:';
  address.search = '';
  address.hash = '';
  return address.href;
}

/** Opens the protocol's WebSocket. */
export function openSocket(): WebSocket {
  const socket = new WebSocket(webSocketURL());
  socket.binaryType = 'arraybuffer';
  return socket;
}

/** Writes bytes to the socket, in messages the host accepts. */
export function writeBytes(socket: Pick<WebSocket, 'send'>, bytes: Uint8Array): void {
  for (let offset = 0; offset < bytes.length; offset += MAX_MESSAGE_BYTES) {
    socket.send(bytes.subarray(offset, offset + MAX_MESSAGE_BYTES));
  }
}

/**
 * The pairing code in the address, `#pair=123456`, which Tether's "Open in Browser" adds.
 * Removes it from the address bar at once, so it is not kept in the history or bookmarked.
 */
export function takePairingCode(): string | null {
  const match = /(?:^#|&)pair=([0-9 ]{6,9})(?:&|$)/.exec(location.hash);
  if (location.hash) {
    history.replaceState(null, '', location.pathname + location.search);
  }
  return match ? match[1].replace(/\D/g, '') : null;
}
