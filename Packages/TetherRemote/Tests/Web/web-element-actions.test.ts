import assert from 'node:assert/strict';
import test from 'node:test';
import { elementArguments } from '../../Web/src/lib/elementActions.ts';

test('Element controls bind the role to the chosen node and send only fields for this action', () => {
  const form = { action: 'assert_ui', target: ' Save ', role: 'Button', condition: 'enabled', other: '#list', direction: 'down', percent: 75 };
  const target = { label: 'Save', role: 'Button' };
  assert.deepEqual(elementArguments(form), { ...target, predicate: 'enabled' });
  assert.deepEqual(elementArguments({ ...form, action: 'scroll' }), { until: target, inside: { identifier: 'list' }, direction: 'down' });
  assert.deepEqual(elementArguments({ ...form, action: 'drag' }), { from: target, to: { identifier: 'list' } });
  assert.deepEqual(elementArguments({ ...form, action: 'set_slider', target: '#volume', role: '' }), { identifier: 'volume', value: 75 });
  assert.equal(elementArguments({ ...form, target: '#' }), null);
  assert.equal(elementArguments({ ...form, action: 'drag', other: '' }), null);
});
