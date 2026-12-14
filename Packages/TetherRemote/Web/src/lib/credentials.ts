// This browser's identity and the Macs it paired with.
//
// They live in localStorage, under the page's origin: http://localhost:<port> on the Mac, the
// Mac's own https://<name>.local:<port> on the local network, or the address of the SSH forward
// or HTTPS proxy another machine opens it through. Under a fleet hub many Macs share the hub's
// origin, so each Mac is filed under the key `HostConfig.storageKey` gives, not its host id alone.

const STORAGE_KEY = 'tether.remote.v1';

export interface StorageLike {
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
}

export interface GeneratedIdentity {
  clientId: string;
  privateKey: Uint8Array;
  publicKey: Uint8Array;
}

export interface PairedHost {
  hostId: string;
  hostName: string;
  hostPublicKey: Uint8Array;
}

interface StoredHost {
  /** The Mac's host id, when it is filed under another key; earlier versions left it out. */
  hostId?: string;
  name: string;
  publicKey: string;
  pairedAt: string;
}

interface StoredCredentials {
  clientId: string;
  clientName: string;
  privateKey: string;
  publicKey: string;
  hosts: Record<string, StoredHost>;
}

function toBase64(bytes: Uint8Array): string {
  let text = '';
  for (const byte of bytes) text += String.fromCharCode(byte);
  return btoa(text);
}

function fromBase64(text: string): Uint8Array {
  return Uint8Array.from(atob(text), (character) => character.charCodeAt(0));
}

/**
 * "Chrome on macOS", the name Tether lists this browser under: the browser and the system it runs
 * on. (Not "on this Mac": through an SSH forward the page is on localhost of another machine.)
 * iPadOS Safari presents itself as a Mac; a touch screen tells them apart.
 */
export function browserName(
  userAgent = globalThis.navigator?.userAgent ?? '',
  maxTouchPoints = globalThis.navigator?.maxTouchPoints ?? 0,
): string {
  const browsers: ReadonlyArray<[RegExp, string]> = [
    [/\b(Edg|EdgiOS|EdgA)\//, 'Edge'],
    [/\b(OPR|OPT)\//, 'Opera'],
    [/\b(Firefox|FxiOS)\//, 'Firefox'],
    [/\b(Chrome|HeadlessChrome|Chromium|CriOS)\//, 'Chrome'],
    // Nearly every browser ends in "Safari/"; only Safari also gives its own version before it.
    [/\bVersion\/[\d.]+.*\bSafari\//, 'Safari'],
  ];
  const systems: ReadonlyArray<[RegExp, string]> = [
    [/\biPad\b/, 'iPadOS'],
    [/\b(iPhone|iPod)\b/, 'iOS'],
    [/\bAndroid\b/, 'Android'],
    [/\bCrOS\b/, 'ChromeOS'],
    [/\bMacintosh\b/, maxTouchPoints > 1 ? 'iPadOS' : 'macOS'],
    [/\bWindows\b/, 'Windows'],
    [/\bLinux\b/, 'Linux'],
  ];
  const browser = browsers.find(([pattern]) => pattern.test(userAgent))?.[1] ?? 'A web browser';
  const system = systems.find(([pattern]) => pattern.test(userAgent))?.[1];
  return system ? `${browser} on ${system}` : browser;
}

/** The wording earlier versions stored; replaced with `browserName()` when read. */
const OLD_NAME_SUFFIX = ' on this Mac';

class MemoryStorage implements StorageLike {
  #items = new Map<string, string>();
  getItem(key: string): string | null { return this.#items.get(key) ?? null; }
  setItem(key: string, value: string): void { this.#items.set(key, String(value)); }
}

function availableStorage(): StorageLike {
  try {
    const storage = window.localStorage;
    storage.getItem(STORAGE_KEY);
    return storage;
  } catch {
    // Storage is off (some private modes): pairing lasts until the page is closed.
    return new MemoryStorage();
  }
}

export class Credentials {
  #storage: StorageLike;
  #data: StoredCredentials;
  #generate: () => GeneratedIdentity;
  #storageKey: string;

  /** Loads the identity, making one with `generateIdentity` the first time. */
  constructor(generateIdentity: () => GeneratedIdentity, storage: StorageLike = availableStorage(), member?: string) {
    this.#storage = storage;
    this.#generate = generateIdentity;
    this.#storageKey = member ? `${STORAGE_KEY}:${member}` : STORAGE_KEY;
    let data: Partial<StoredCredentials> | null = null;
    try {
      data = JSON.parse(storage.getItem(this.#storageKey) ?? 'null') as Partial<StoredCredentials> | null;
    } catch {
      data = null;
    }
    let stored: StoredCredentials;
    if (!data || typeof data.clientId !== 'string' || !data.privateKey || !data.publicKey) {
      const identity = generateIdentity();
      stored = {
        clientId: identity.clientId,
        clientName: browserName(),
        privateKey: toBase64(identity.privateKey),
        publicKey: toBase64(identity.publicKey),
        hosts: {},
      };
    } else {
      const clientName = typeof data.clientName !== 'string' || data.clientName.endsWith(OLD_NAME_SUFFIX)
        ? browserName()
        : data.clientName;
      stored = {
        clientId: data.clientId,
        clientName,
        privateKey: data.privateKey,
        publicKey: data.publicKey,
        hosts: data.hosts ?? {},
      };
    }
    this.#data = stored;
    this.#save();
  }

  #save(): void {
    try {
      this.#storage.setItem(this.#storageKey, JSON.stringify(this.#data));
    } catch {
      // Full or refused: the credentials still work for this visit.
    }
  }

  forMember(member: string): Credentials {
    return new Credentials(this.#generate, this.#storage, member);
  }

  get clientId(): string { return this.#data.clientId; }
  get clientName(): string { return this.#data.clientName; }
  get privateKey(): Uint8Array { return fromBase64(this.#data.privateKey); }
  get publicKey(): Uint8Array { return fromBase64(this.#data.publicKey); }

  /** The paired Mac filed under this key (its host id unless a fleet hub serves the page), or null. */
  host(key: string): PairedHost | null {
    const host = this.#data.hosts[key];
    if (!host) return null;
    return { hostId: host.hostId ?? key, hostName: host.name, hostPublicKey: fromBase64(host.publicKey) };
  }

  /** Remembers a Mac after pairing, under `key`. */
  rememberHost({ hostId, hostName, hostPublicKey }: PairedHost, key: string = hostId): void {
    this.#data.hosts[key] = {
      hostId,
      name: hostName,
      publicKey: toBase64(hostPublicKey),
      pairedAt: new Date().toISOString(),
    };
    this.#save();
  }

  /** Follows a Mac's new name. */
  renameHost(key: string, hostName: string): void {
    const host = this.#data.hosts[key];
    if (host && host.name !== hostName) {
      host.name = hostName;
      this.#save();
    }
  }

  /** Forgets a Mac that revoked this browser; connecting again needs a new code. */
  forgetHost(key: string): void {
    delete this.#data.hosts[key];
    this.#save();
  }
}
