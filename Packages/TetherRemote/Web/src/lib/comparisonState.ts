import type { Device } from '../types.ts';
import { compare, pin, readChecks, sameTarget } from './comparison.ts';
import type { Attempt, Link, Target } from './comparison.ts';
import { LiveStore } from './liveStore.ts';

type Choice = Pick<Device, 'id' | 'registrationId'>;
type State = {
  open: boolean;
  choices: Choice[];
  source: string;
  attempts: Attempt[];
  busy: boolean;
  error: string | null;
};

/** Lives in the page, above the reconnecting canvas. Keep the reviewed flow
 * and outcomes in memory. A control grant only lives for the current run. */
export class Comparison extends LiveStore<State> {
  #job: AbortController | null = null;
  readonly host: string | null;

  constructor(host: string | null) {
    super({ open: false, choices: [{ id: '' }, { id: '' }], source: '', attempts: [], busy: false, error: null });
    this.host = host;
  }

  stop() { this.#job?.abort(); }

  show(open: boolean) {
    if (!open) this.stop();
    this.set({ ...this.getSnapshot(), open });
  }

  choose(index: number, device?: Device) {
    const state = this.getSnapshot();
    if (state.busy || state.attempts.length) return;
    const choice = { id: device?.id ?? '', registrationId: device?.state === 'booted' ? device.registrationId : undefined };
    this.set({ ...state, choices: state.choices.map((old, i) => index === i ? choice : old), error: null });
  }

  edit(source: string) {
    const state = this.getSnapshot();
    if (!state.busy && !state.attempts.length) this.set({ ...state, source, error: null });
  }

  clear() {
    if (!this.#job) this.set({ ...this.getSnapshot(), attempts: [], error: null });
  }

  async run(link: Link, devices: () => Device[], retry?: Attempt, confirmed?: Target | null) {
    const state = this.getSnapshot();
    if (this.#job || (!retry && state.attempts.length)) return;
    const job = new AbortController();
    this.#job = job;
    try {
      const checks = readChecks(state.source);
      if (!this.host || this.host !== link.config?.storageKey) throw new Error();
      let targets: Target[];
      if (retry) {
        if (!state.attempts.includes(retry) || !retry.retry || !confirmed || !sameTarget(confirmed, link, devices())
          || retry.target.host !== confirmed.host || retry.target.id !== confirmed.id
          || retry.target.registration !== confirmed.registration || retry.target.platform !== confirmed.platform) throw new Error();
        targets = [confirmed];
      } else {
        targets = state.choices.map(choice => {
          const found = devices().filter(d => choice.id === d.id);
          if (found.length !== 1 || (choice.registrationId && found[0].registrationId !== choice.registrationId)) throw new Error();
          return pin(link, found[0]);
        });
      }
      // Consume before any asynchronous work. A lost answer cannot repeat input.
      const attempts = state.attempts.map(old => old === retry ? { ...old, retry: false } : old);
      this.set({ ...state, attempts, busy: true, error: null });
      const next = await compare(link, devices, checks, targets, job.signal);
      this.set({ ...this.getSnapshot(), attempts: [...attempts, ...next] });
    } catch {
      this.set({ ...this.getSnapshot(), error: 'Could not validate the flow or keep control. Review the file and both devices before trying again.' });
    } finally {
      this.#job = null;
      this.set({ ...this.getSnapshot(), busy: false });
    }
  }
}
