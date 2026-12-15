export class LiveStore<T> {
  #value: T;
  #equals: (a: T, b: T) => boolean;
  #listeners = new Set<() => void>();

  constructor(value: T, equals: (a: T, b: T) => boolean = Object.is) {
    this.#value = value;
    this.#equals = equals;
  }

  subscribe = (listener: () => void): (() => void) => {
    this.#listeners.add(listener);
    return () => { this.#listeners.delete(listener); };
  };

  /** The same object until a different value is set. */
  getSnapshot = (): T => this.#value;

  set(value: T): void {
    if (this.#equals(this.#value, value)) return;
    this.#value = value;
    for (const listener of this.#listeners) listener();
  }
}
