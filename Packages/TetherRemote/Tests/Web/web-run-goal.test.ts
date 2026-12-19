import assert from 'node:assert/strict';
import test from 'node:test';
import {
  GET_RUN_GOAL, SET_RUN_GOAL, offersRunGoal, problemSentence, runGoalChange, runGoalStatus,
} from '../../Web/src/lib/runGoal.ts';
import type { RemoteResult } from '../../Web/src/types.ts';

function reply(value: unknown): RemoteResult {
  return { type: 'tool', text: JSON.stringify(value), isError: false, truncated: false };
}

const host = {
  enabled: false,
  changeable: true,
  title: 'Let Agents Hand Goals to a Model',
  description: 'The text of each screen the model works on goes to that program’s vendor.',
  sources: [
    { key: 'claude_code', title: 'Claude Code', ready: true },
    { key: 'antigravity', title: 'Antigravity', ready: false, problem: '"antigravity" was not found' },
  ],
};

test('The switch shows only when the host gives this browser both of its tools', () => {
  assert.equal(offersRunGoal(new Set([GET_RUN_GOAL, SET_RUN_GOAL])), true);
  assert.equal(offersRunGoal(new Set([GET_RUN_GOAL])), false);
  assert.equal(offersRunGoal(new Set(['set_tether_setting'])), false);
});

test('A change names the value the page showed', () => {
  const off = runGoalStatus(reply(host));
  assert.deepEqual(runGoalChange(off, true), { enabled: true, expected: false });
  const on = runGoalStatus(reply({ ...host, enabled: true }));
  assert.deepEqual(runGoalChange(on, false), { enabled: false, expected: true });
});

test('The demo answers off, unchangeable, with its reason and no programs', () => {
  const demo = runGoalStatus(reply({ ...host, changeable: false, reason: 'Off in the demo: its devices are pictures.', sources: [] }));
  assert.equal(demo.changeable, false);
  assert.equal(demo.reason, 'Off in the demo: its devices are pictures.');
  assert.deepEqual(demo.sources, []);
});

test('Only the fields the page shows are kept, and a malformed answer is refused', () => {
  const status = runGoalStatus(reply({ ...host, sources: [{ ...host.sources[1], program: '/Users/someone/bin/x' }], extra: 1 }));
  assert.deepEqual(Object.keys(status).sort(), ['changeable', 'description', 'enabled', 'sources', 'title']);
  assert.deepEqual(status.sources[0], { key: 'antigravity', title: 'Antigravity', ready: false, problem: '"antigravity" was not found' });
  for (const bad of [null, {}, { ...host, enabled: 'yes' }, { ...host, sources: [{ key: 'x' }] }, { ...host, reason: 3 }]) {
    assert.throws(() => runGoalStatus(reply(bad)));
  }
  assert.throws(() => runGoalStatus({ type: 'done' }));
});

test('A missing program reads as a sentence', () => {
  assert.equal(problemSentence('"codex" was not found'), '"codex" was not found.');
  assert.equal(problemSentence('Already a sentence.'), 'Already a sentence.');
});
