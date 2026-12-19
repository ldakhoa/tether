// Checks what the Info tab says about a simulator's slim start and its runtime's shared cache:
// that `describe_simulator`'s JSON is read whole, that the rows show only when they should, and
// that the demo's simulators show no warning.

import assert from 'node:assert/strict';
import { test } from 'node:test';
import { DemoHost } from '../../Web/src/demo/host.ts';
import { DEVICES, IPHONE_ID, PIXEL_ID } from '../../Web/src/demo/screens.ts';
import {
  parseSimulatorDetails,
  runtimeName,
  SHARED_CACHE_QUESTION_MESSAGE,
  sharedCacheBuildArguments,
  sharedCacheCommands,
  sharedCacheExplanation,
  sharedCacheQuestion,
  sharedCacheValue,
  showsSlimDetails,
  slimExplanation,
  slimFootnote,
  slimRestartArguments,
  slimRestartTitle,
  slimVersion,
  type SimulatorDetails,
} from '../../Web/src/lib/simulatorDetails.ts';
import type { RemoteResult } from '../../Web/src/types.ts';

const RUNTIME = 'com.apple.CoreSimulator.SimRuntime.iOS-26-3';
const reply = (value: unknown): RemoteResult => ({ type: 'tool', text: JSON.stringify(value), isError: false } as RemoteResult);
const details = (overrides: Partial<SimulatorDetails> = {}): SimulatorDetails =>
  ({ slim: false, slimOffered: true, keptFeatures: [], runtime: RUNTIME, building: false, ...overrides });

test('reads describe_simulator whole, and an unknown status as unknown', () => {
  assert.deepEqual(parseSimulatorDetails(reply({
    id: '00000000-0000-0000-0000-00000000A001', name: 'Test iPhone', slim: true, slim_offered: true,
    runtime: RUNTIME, service_tier: 'lean', kept_features: ['push', 'siri'], shared_cache: 'restart_needed', building: true,
  })), {
    slim: true, slimOffered: true, serviceTier: 'lean', keptFeatures: ['push', 'siri'], sharedCache: 'restart_needed',
    runtime: RUNTIME, building: true,
  });
  // Older hosts send neither field.
  const older = parseSimulatorDetails(reply({ slim: false, slim_offered: true }));
  assert.deepEqual([older.keptFeatures, older.building], [[], false]);
  assert.equal(parseSimulatorDetails(reply({ slim: false, slim_offered: false, shared_cache: 'later' })).sharedCache, undefined);
});

test('the Shared Cache row shows only when the cache is missing or needs a restart', () => {
  assert.equal(sharedCacheValue(details({ sharedCache: 'missing' })), 'Missing');
  assert.equal(sharedCacheValue(details({ sharedCache: 'restart_needed' })), 'Restart Needed');
  assert.equal(sharedCacheValue(details({ sharedCache: 'present' })), null);
  assert.equal(sharedCacheValue(details()), null);
  assert.equal(sharedCacheValue(null), null);
});

test('the shared-cache popover says what a build costs and names the commands', () => {
  const missing = details({ sharedCache: 'missing' });
  assert.match(sharedCacheExplanation(missing), /several times the memory/);
  assert.match(sharedCacheExplanation(missing), /about 4 GB/);
  assert.match(sharedCacheExplanation(missing), /macOS update/);
  assert.match(sharedCacheExplanation(details({ sharedCache: 'restart_needed' })), /once it restarts/);
  assert.match(sharedCacheCommands(missing), new RegExp(`dyld_shared_cache update ${RUNTIME.replaceAll('.', '\\.')}`));
  assert.match(sharedCacheCommands(missing), /remove/);
});

test('the Version row offers the other way to start, as the Mac does', () => {
  const full = details();
  assert.equal(slimVersion(full), 'Full');
  assert.equal(slimRestartTitle(full), 'Restart as Slim Simulator');
  assert.deepEqual(slimRestartArguments(full), { slim: true });
  assert.match(slimExplanation(full), /Runs every background service/);

  const slim = details({ slim: true });
  assert.equal(slimVersion(slim), 'Slim');
  assert.equal(slimRestartTitle(slim), 'Restart as Full Simulator');
  assert.deepEqual(slimRestartArguments(slim), { slim: false });

  const older = details({ slimOffered: false });
  assert.equal(showsSlimDetails(older), false);
  assert.equal(slimRestartTitle(older), null);

  const lean = details({ slim: true, serviceTier: 'lean' });
  assert.equal(slimVersion(lean), 'Lean');
  assert.equal(slimRestartTitle(lean), 'Restart with Saved Settings');
  assert.deepEqual(slimRestartArguments(lean), {});
  assert.match(slimExplanation(lean), /some background services/);
  assert.doesNotMatch(slimExplanation(lean), /Features kept on/);
  assert.match(slimExplanation(details({ slim: true, serviceTier: 'lean', keptFeatures: ['push', 'siri'] })),
    /until this simulator shuts down\. Features kept on: push, siri\.$/);
});

test('the Slim popover says the choice is kept, as the Mac does, except for a fleet run', () => {
  assert.equal(slimFootnote(details()), 'Tether starts this simulator the same way from now on.');
  assert.equal(slimFootnote(details({ serviceTier: 'lean' })), 'Your saved settings haven’t changed.');
});

test('the question before a build names the runtime and what it costs', () => {
  assert.equal(runtimeName(RUNTIME), 'iOS 26.3');
  assert.equal(runtimeName('com.apple.CoreSimulator.SimRuntime.watchOS-12-0'), 'watchOS 12.0');
  assert.equal(runtimeName('something else'), null);
  assert.equal(sharedCacheQuestion(details()), 'Build the shared cache of iOS 26.3?');
  assert.equal(sharedCacheQuestion(details({ runtime: undefined })), 'Build the shared cache of this runtime?');
  assert.match(SHARED_CACHE_QUESTION_MESSAGE, /a few minutes/);
  assert.match(SHARED_CACHE_QUESTION_MESSAGE, /about 4 GB/);
});

test('the demo’s simulators show no shared-cache warning, and its emulator is not described', () => {
  const host = new DemoHost({ render: async () => new Uint8Array(), screenshot: async () => new Uint8Array(), agent: false });
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  const events: any[] = [];
  const session = host.connect((event) => events.push(event));
  let requestId = 0;
  const call = (deviceId: string, tool: string) => {
    requestId += 1;
    session.handle({ type: 'callTool', requestId, deviceId, tool, argumentsJson: '{"format":"json"}' } as { type: string });
    return events.find((event) => event.type === 'reply' && event.requestId === requestId).result as RemoteResult & { isError: boolean };
  };
  for (const spec of DEVICES.filter((device) => device.kind === 'simulator')) {
    assert.equal(sharedCacheValue(parseSimulatorDetails(call(spec.id, 'describe_simulator'))), null, spec.id);
  }
  assert.ok(DEVICES.some((device) => device.id === IPHONE_ID));
  // The page's own arguments pass the host's list of what a browser may send, and a runtime
  // named by the page is refused as the real host refuses it.
  const build = (json: string) => {
    requestId += 1;
    session.handle({ type: 'callTool', requestId, deviceId: IPHONE_ID, tool: 'build_shared_cache', argumentsJson: json } as { type: string });
    return events.find((event) => event.type === 'reply' && event.requestId === requestId).result as RemoteResult & { isError: boolean; text: string };
  };
  assert.equal(build(JSON.stringify(sharedCacheBuildArguments())).isError, false);
  const named = build(JSON.stringify({ runtime: RUNTIME }));
  assert.equal(named.isError, true);
  assert.match(named.text, /build_shared_cache: a browser cannot pass "runtime"\./);
  assert.equal(call(PIXEL_ID, 'describe_simulator').isError, true);
});
