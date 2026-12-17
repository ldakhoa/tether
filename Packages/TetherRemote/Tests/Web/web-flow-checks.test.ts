import assert from 'node:assert/strict';
import { test } from 'node:test';
import { FlowCapture, flowFile, flowSteps } from '../../Web/src/lib/flowCapture.ts';
import type { Press, ReplayStep } from '../../Web/src/lib/flowCapture.ts';
import { withChecks } from '../../Web/src/lib/flowChecks.ts';
import { changes } from '../../Web/src/lib/flowEffects.ts';
import type { Change } from '../../Web/src/lib/flowEffects.ts';
import { finishPass } from '../../Web/src/lib/flowReplay.ts';
import type { StepResult } from '../../Web/src/lib/flowReplay.ts';

const added: Change = { list: 'appear', item: { text: 'Đã lưu', role: 'StaticText' } };
const removed: Change = { list: 'gone', item: { id: 'pending' } };
const checked: Change = { list: 'appear', item: { id: 'switch', checked: false, selected: true } };
const saved: Change = { list: 'appear', item: { id: 'saved' } };
const tap = (): Press => ({ tap: { id: 'save' } });
const passed = (observed?: Change[] | null): StepResult => ({ status: 'passed', elapsed_ms: 1, evidence: {}, observed });

function draft(...presses: Press[]) {
  const capture = new FlowCapture(false);
  capture.edit(presses);
  capture.setPaused(true);
  return capture;
}

test('only matching observations on the same action survive, including launch offsets, long presses and explicit false', () => {
  const first = tap();
  const second: Press = { long_press: { target: { id: 'menu' }, duration_ms: 600 } };
  const last = tap();
  const capture = draft(first, second, last);
  const steps = flowSteps(capture.selection().steps, 'com.example.Notes', true);
  const reports = [passed(), passed(), passed([added, removed]), passed([checked]), passed([saved])];
  finishPass(capture, 'match', steps, new Map(reports.entries()));
  const verification = finishPass(capture, 'verify', steps, new Map([passed(), passed(),
    passed([{ list: 'appear', item: { role: 'text', text: 'Đã lưu' } }, saved]),
    passed([{ list: 'appear', item: { selected: true, checked: false, id: 'switch' } }]), passed([added])].entries()))!;
  assert.equal(verification.count, 2);
  assert.equal(verification.verifyOnly, 0);
  assert.deepEqual(withChecks(first, verification.additions), { tap: { id: 'save' }, expect: { appear: [added.item] } });
  assert.deepEqual(changes(withChecks(second, verification.additions).expect), [checked]);
  assert.equal(withChecks(last, verification.additions), last);
  assert.doesNotMatch(flowFile('Draft', '', capture.selection().steps, '').yaml, /expect|Đã lưu|pending|saved/);
  capture.adoptChecks(verification.additions);
  const actions = capture.selection().steps;
  assert.deepEqual(actions, [withChecks(first, verification.additions), withChecks(second, verification.additions), last]);
  assert.deepEqual(flowFile('Draft', '', actions, '').yaml.split('\n').filter(line => line.startsWith('  - '))
    .map(line => JSON.parse(line.slice(4))), actions);
  assert.equal(first.expect, undefined);
});

test('absence of Match, an unreadable result and no observed changes have different Verify behavior', () => {
  const presses = [tap(), tap(), tap(), tap()];
  const capture = draft(...presses);
  finishPass(capture, 'match', presses, new Map([passed(), passed(null), passed([]), passed([saved])].entries()));
  const verified = finishPass(capture, 'verify', presses, new Map([passed([saved]), passed([saved]), passed([saved]), passed(null)].entries()))!;
  assert.equal(verified.count, 1);
  assert.equal(verified.verifyOnly, 1);
  assert.deepEqual([...verified.additions.keys()], [presses[1]]);
  assert.deepEqual(capture.candidates(presses[1]), { included: [saved], excluded: [], verifyOnly: true });
  capture.removeCandidate(1, saved);
  assert.deepEqual(capture.confirmChanges(presses[1], [saved, added]), [added]);
  assert.deepEqual(capture.confirmChanges(presses[1], null), []);
  assert.deepEqual(capture.candidates(presses[1])?.included, []);
  capture.startMatch();
  assert.deepEqual(capture.confirmChanges(presses[1], [added]), []);
});

test('exclusions follow manual check edits and matched ID replacements, not a different press', () => {
  const press = tap();
  const capture = draft(press);
  capture.observeMatch(press, [added, removed]);
  const previous = capture.getSnapshot().steps;
  capture.removeCandidate(0, added);
  assert.notEqual(previous, capture.getSnapshot().steps);
  capture.editPress(0, { changes: [checked] });
  capture.editPress(0, { id: 'continue', matched: true });
  const updated = capture.getSnapshot().steps[0] as Press;
  assert.deepEqual(capture.confirmChanges(updated, [added, removed]), [removed]);
  assert.deepEqual(capture.candidates(updated)?.excluded, [added]);
  capture.startMatch();
  capture.observeMatch(updated, structuredClone([added, removed]));
  assert.deepEqual(capture.confirmChanges(updated, [added, removed]), [removed]);
  capture.removeCandidate(0);
  assert.deepEqual(capture.confirmChanges(updated, [added, removed]), [added, removed]);
  capture.editPress(0, { id: 'other' });
  assert.equal(capture.candidates(capture.getSnapshot().steps[0] as Press), undefined);
});

test('Match provenance stays out of tap and long press selectors during Verify and export', () => {
  const capture = draft({ tap: [0.1, 0.2], viewport: [100, 200] },
    { long_press: { target: [0.3, 0.4], duration_ms: 650 }, viewport: [100, 200] });
  capture.editPress(0, { id: 'save', matched: true });
  capture.editPress(1, { id: 'menu', matched: true });
  const actions = capture.selection().steps;
  assert.deepEqual(actions, [tap(), { long_press: { target: { id: 'menu' }, duration_ms: 650 } }]);
  assert.doesNotMatch(flowFile('Draft', '', actions, '').yaml, /matched|viewport/);
});

test('manual checks win over duplicate and contradictory suggestions, without exceeding the runner limit', () => {
  const press: Press = { ...tap(), expect: { appear: [saved.item, ...Array.from({ length: 62 }, (_, index) => ({ id: `row${index}` }))] } };
  const capture = draft(press);
  const observed: Change[] = [saved, { list: 'gone', item: saved.item }, added, removed];
  capture.observeMatch(press, observed);
  const extra = capture.confirmChanges(press, observed);
  assert.deepEqual(extra, [added]);
  const output = withChecks(press, new Map([[press, extra]]));
  assert.equal(changes(output.expect).length, 64);
  assert.equal(changes(press.expect).length, 63);
  capture.removeCandidate(0, added);
  assert.deepEqual(capture.confirmChanges(press, observed), [removed]);
  capture.editPress(0, { changes: [] });
  const updated = capture.getSnapshot().steps[0] as Press;
  assert.ok(!capture.confirmChanges(updated, observed).includes(saved));
});

test('partial, failed and stale passes cannot contribute checks, even if an earlier press succeeded', () => {
  const press = tap();
  const capture = draft(press, tap());
  const steps = capture.selection().steps;
  const reports = new Map([[0, passed([added])]]);
  assert.equal(finishPass(capture, 'match', steps, reports), undefined);
  assert.equal(capture.candidates(press), undefined);
  reports.set(1, { ...passed(), status: 'failed' });
  assert.equal(finishPass(capture, 'verify', steps, reports), undefined);
  reports.set(1, passed());
  capture.editPress(0, { id: 'different' });
  assert.equal(finishPass(capture, 'verify', steps, reports), undefined);
  assert.equal(capture.candidates(press), undefined);
});

test('private drafts, refused input and discarded or unobserved proposals cannot be promoted', () => {
  for (const reason of ['private', 'refused', 'hidden', 'unknown', 'manual', 'disabled']) {
    const press = tap();
    const capture = draft(press);
    capture.observeMatch(press, [added]);
    const proposal = capture.confirmChanges(press, [added]);
    if (reason === 'private') capture.receive({ deviceId: 'test', action: 'private' },
      { deviceId: 'test', streamId: 1, orientation: 'portrait', pointWidth: 100, pointHeight: 200 }, 1);
    if (reason === 'refused') capture.refused();
    if (reason === 'hidden') capture.removeCandidate(0, added);
    if (reason === 'unknown') proposal.push(removed);
    if (reason === 'manual') capture.editPress(0, { id: 'manual' });
    if (reason === 'disabled') capture.forgetObservations();
    const before = capture.getSnapshot().steps;
    capture.adoptChecks(new Map([[press, proposal]]));
    assert.equal(capture.getSnapshot().steps, before);
  }
  const press = tap();
  const capture = draft(press);
  capture.splice(1, 0, { type: { secret: 'TEST' } });
  const steps: ReplayStep[] = capture.selection().steps;
  const reports = new Map([[0, passed([added])], [1, passed()]]);
  finishPass(capture, 'match', steps, reports);
  assert.equal(capture.candidates(press), undefined);
  assert.equal(finishPass(capture, 'verify', steps, reports)?.count, 0);
});

test('optional checks reject dynamic content, credentials, anonymous labels, unsafe roles and variable substitution', () => {
  const press = tap();
  const capture = draft(press);
  const label = (text: string): Change => ({ list: 'appear', item: { text, role: 'StaticText' } });
  const identifier = (id: string): Change => ({ list: 'gone', item: { id } });
  const observed: Change[] = [added, ...['Today', '2 items', '10:45', 'OTP example', 'user@example.com', '${KEY}', '••••'].map(label),
    ...['card.pin', 'bearerToken', 'api-key', 'row1024', 'invalid id', 'a'.repeat(35)].map(identifier),
    { list: 'appear', item: { text: 'Hidden' } }, { list: 'gone', item: { text: 'Open', role: '${KEY}' } }];
  capture.observeMatch(press, observed);
  assert.deepEqual(capture.confirmChanges(press, observed), [added]);
});
