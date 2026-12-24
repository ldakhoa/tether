// The browser's notifications for what devices need their person for (deviceRequests.ts). Checked
// under Node with a made-up `Notification`.

import type { DeviceRequest } from './deviceRequests.ts';

interface NotificationLike {
  onclick: ((event: Event) => void) | null;
  close(): void;
}

export interface NotificationClass {
  new (title: string, options?: { body?: string; tag?: string }): NotificationLike;
  readonly permission: NotificationPermission;
  requestPermission(): Promise<NotificationPermission>;
}

/** `off`: allowed, and switched off in the page's settings. */
export type NotificationState = 'unsupported' | 'default' | 'denied' | 'on' | 'off';

const ANNOUNCED_KEY = 'tether.remote.announcedRequests';
const OFF_KEY = 'tether.remote.requestNotifications';
/** Requests remembered as announced. */
const ANNOUNCED_LIMIT = 100;

interface NotifierOptions {
  Notification: NotificationClass | undefined;
  /** Whether the page came over HTTPS or from this computer; browsers show nothing otherwise. */
  secure: boolean;
  /** For the tab: what was announced, also after a reload. */
  session: Pick<Storage, 'getItem' | 'setItem'>;
  /** For the browser: whether the person switched notifications off. */
  local: Pick<Storage, 'getItem' | 'setItem'>;
  /** Brings the page to the front and shows the request's device. */
  open: (request: DeviceRequest) => void;
}

function read(storage: Pick<Storage, 'getItem'>, key: string): string | null {
  try { return storage.getItem(key); } catch { return null; }
}

function write(storage: Pick<Storage, 'setItem'>, key: string, value: string): void {
  try { storage.setItem(key, value); } catch { /* It holds until the page is loaded again. */ }
}

export class RequestNotifier {
  readonly #options: NotifierOptions;
  readonly #listeners = new Set<() => void>();
  readonly #shown = new Map<string, NotificationLike>();
  #announced: string[];
  #off: boolean;
  #refused = false;

  constructor(options: NotifierOptions) {
    this.#options = options;
    this.#off = read(options.local, OFF_KEY) === 'off';
    let announced: unknown = null;
    try { announced = JSON.parse(read(options.session, ANNOUNCED_KEY) ?? '[]'); } catch { /* Starts empty. */ }
    this.#announced = Array.isArray(announced) ? announced.filter((id) => typeof id === 'string') : [];
  }

  subscribe = (listener: () => void): (() => void) => {
    this.#listeners.add(listener);
    return () => this.#listeners.delete(listener);
  };
  getSnapshot = (): NotificationState => {
    const { Notification, secure } = this.#options;
    if (!Notification || !secure || this.#refused) return 'unsupported';
    if (Notification.permission !== 'granted') return Notification.permission;
    return this.#off ? 'off' : 'on';
  };

  /** Switches notifications on or off, from a click: the browser may ask the person. */
  async setOn(on: boolean): Promise<void> {
    this.#off = !on;
    write(this.#options.local, OFF_KEY, on ? 'on' : 'off');
    if (on && this.getSnapshot() === 'default') {
      try { await this.#options.Notification?.requestPermission(); } catch { /* The state says what came of it. */ }
    }
    this.#changed();
  }

  /**
   * Follows the list. A new request is announced when its card is not in front of the person: the
   * page is hidden, or shows another device. Each one counts as new once, announced or not.
   */
  update(requests: readonly DeviceRequest[], hidden: boolean, shownId: string | null): void {
    const open = new Set(requests.map((request) => request.id));
    for (const [id, notification] of this.#shown) {
      if (open.has(id)) continue;
      this.#shown.delete(id);
      notification.close();
    }
    const fresh = requests.filter((request) => !this.#announced.includes(request.id));
    if (!fresh.length) return;
    this.#announced = [...this.#announced, ...fresh.map((request) => request.id)].slice(-ANNOUNCED_LIMIT);
    write(this.#options.session, ANNOUNCED_KEY, JSON.stringify(this.#announced));
    for (const request of fresh) {
      if (hidden || (request.device !== null && request.device !== shownId)) this.#post(request);
    }
  }

  /** Takes every notification away, as the page goes. */
  closeAll(): void {
    for (const notification of this.#shown.values()) notification.close();
    this.#shown.clear();
  }

  #post(request: DeviceRequest): void {
    const { Notification, open } = this.#options;
    if (!Notification || this.getSnapshot() !== 'on') return;
    try {
      const notification = new Notification(request.title, {
        body: [request.deviceName, request.message].filter(Boolean).join(' · '), tag: request.id,
      });
      notification.onclick = () => {
        notification.close();
        open(request);
      };
      this.#shown.set(request.id, notification);
    } catch {
      // Android's Chrome has the class and refuses to make one from a page.
      this.#refused = true;
      this.#changed();
    }
  }

  #changed(): void {
    for (const listener of this.#listeners) listener();
  }
}

/** The line under the switch in the page's settings. */
export function notificationNote(state: NotificationState): string {
  switch (state) {
    case 'unsupported':
      return 'Notifications need HTTPS or localhost, and a browser that lets pages show them. The tab’s title counts what is open.';
    case 'denied':
      return 'This browser blocks them. Allow notifications for this page in the browser’s site settings.';
    default:
      return 'Says when a device needs you while this page is hidden or shows another device.';
  }
}
