// A control's accessible name contains the text it shows, so a person who speaks the label (voice
// control) or hears it (a screen reader) gets the same words as a person who reads the page.

import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { failureLinkLabel, navigationNames } from '../Web/src/dashboard.ts';

test('a navigation link shows its own text, so only the collapsed sidebar gives it a name and a tooltip', () => {
  assert.deepEqual(navigationNames('Devices', false), {});
  assert.deepEqual(navigationNames('Devices', true), { 'aria-label': 'Devices', title: 'Devices' });
});

test('a failure-count link keeps the text it shows whole', () => {
  const link = { label: 'Product', count: 1 };
  assert.ok(failureLinkLabel(link).includes(`${link.label} ${link.count}`));
  assert.equal(failureLinkLabel(link), 'Product 1 failure. Open first affected flow');
  assert.equal(failureLinkLabel({ label: 'Flaky', count: 3 }), 'Flaky 3 failures. Open first affected flow');
});

test('the history range buttons of the Resources page are a group named Time range', () => {
  const page = readFileSync(new URL('../Web/src/main.tsx', import.meta.url), 'utf8');
  assert.match(page, /<div role="group" aria-label="Time range"[^>]*>\s*\{fleet\.ranges\.map\(/);
});
