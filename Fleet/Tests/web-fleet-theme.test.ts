import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { runInNewContext } from 'node:vm';
import { initializeTheme, setTheme, theme } from '../Web/src/theme.ts';

const bootstrap = readFileSync(new URL('../Web/public/theme.js', import.meta.url), 'utf8');

test('before first paint only explicit Fleet themes override the system', () => {
  for (const stored of [null, 'system', 'light', 'dark', 'other', 'LIGHT']) {
    const dataset: Record<string, string> = {};
    runInNewContext(bootstrap, { document: { documentElement: { dataset } }, localStorage: {
      getItem: (key: string) => key === 'tether.fleet.theme' ? stored : null,
    } });
    assert.equal(dataset.fleetTheme, stored === 'light' || stored === 'dark' ? stored : undefined);
  }
  assert.doesNotThrow(() => runInNewContext(bootstrap, {}));
});

test('theme follows storage, page restoration and system reset with a page-only fallback', t => {
  const listeners = new Map<string, (event: object) => void>();
  const dataset: Record<string, string> = {};
  let stored: string | null = 'dark';
  let blocked = false;
  const storage = {
    getItem() { if (blocked) throw new Error(); return stored; },
    setItem(key: string, value: string) { if (blocked) throw new Error(); stored = value; },
    removeItem() { if (blocked) throw new Error(); stored = null; },
  };
  for (const [key, value] of Object.entries({
    document: { documentElement: { dataset } }, localStorage: storage,
    window: { addEventListener: listeners.set.bind(listeners) },
  })) {
    const original = Object.getOwnPropertyDescriptor(globalThis, key);
    Object.defineProperty(globalThis, key, { configurable: true, value });
    t.after(() => original ? Object.defineProperty(globalThis, key, original) : Reflect.deleteProperty(globalThis, key));
  }
  initializeTheme();
  assert.equal(dataset.fleetTheme, 'dark');
  assert.equal(setTheme('light'), true);
  assert.equal(stored, 'light');
  stored = 'dark';
  listeners.get('storage')!({ key: 'other' });
  assert.equal(theme.getSnapshot(), 'light');
  listeners.get('storage')!({ key: 'tether.fleet.theme' });
  assert.equal(theme.getSnapshot(), 'dark');
  stored = null;
  listeners.get('storage')!({ key: null });
  assert.equal(theme.getSnapshot(), 'system');
  stored = 'light';
  listeners.get('pageshow')!({ persisted: true });
  assert.equal(dataset.fleetTheme, 'light');
  blocked = true;
  assert.equal(setTheme('dark'), false);
  assert.equal(dataset.fleetTheme, 'dark');
  listeners.get('storage')!({ key: null });
  assert.equal(theme.getSnapshot(), 'dark');
  blocked = false;
  assert.equal(setTheme('system'), true);
  assert.equal(stored, null);
  assert.equal(dataset.fleetTheme, undefined);
});
