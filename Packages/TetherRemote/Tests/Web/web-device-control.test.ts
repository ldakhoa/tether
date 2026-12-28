import assert from 'node:assert/strict';
import test from 'node:test';
import {
  changeControl, controlChecklist, controlLabel, offersControl, readControl, requestSetup, signingProblem, type ControlCall,
} from '../../Web/src/lib/deviceControl.ts';
import type { Device } from '../../Web/src/types.ts';

const device: Device = {
  id: 'PHONE', name: 'Test iPhone', state: 'booted', platform: 'ios', kind: 'physical', canBoot: false,
};
const live = { enabled: false, live: true, hasTeam: false };

test('only a physical iPhone or iPad on a host offering the whole flow gets setup', () => {
  const tools = new Set(['get_device_control', 'set_up_device_control', 'remove_device_control']);
  assert.ok(offersControl(device, tools));
  assert.ok(offersControl({ ...device, platform: 'ipadOs' }, tools));
  assert.ok(!offersControl({ ...device, kind: 'simulator' }, tools));
  assert.ok(!offersControl({ ...device, platform: 'android' }, tools));
  assert.ok(!offersControl({ ...device, platform: 'watchOs' }, tools));
  assert.ok(offersControl({ ...device, state: 'unavailable' }, tools));
  assert.ok(!offersControl(device, new Set()));
  tools.delete('get_device_control');
  assert.ok(!offersControl(device, tools));
});

test('live input needs no signing team, fallback needs one unless the host has one', () => {
  assert.equal(signingProblem(live, '', ''), '');
  assert.ok(signingProblem({ ...live, live: false }, '', ''));
  assert.equal(signingProblem({ ...live, live: false, hasTeam: true }, '', ''), '');
  assert.ok(signingProblem(live, 'BAD', ''));
  assert.ok(signingProblem(live, 'ABCDE12345', 'com/invalid'));
  assert.equal(signingProblem(live, 'ABCDE12345', 'com.example'), '');
});

test('setup and removal target the named device and report a refusal', async () => {
  const calls: unknown[] = [];
  const call: ControlCall = async (...args) => {
    calls.push(args);
    return { type: 'tool', text: JSON.stringify(live), isError: false, truncated: false };
  };
  assert.equal(controlLabel(await readControl(call, device.id, { controlKey: () => 'current' })), 'Set Up Control…');
  await changeControl(call, device.id, false, '', '');
  await changeControl(call, device.id, false, 'ABCDE12345', 'com.example');
  assert.equal(controlLabel({ ...live, enabled: true }), 'Control Settings…');
  await changeControl(call, device.id, true, 'ABCDE12345', 'com.example');
  assert.deepEqual(calls, [
    ['PHONE', 'get_device_control', {}],
    ['PHONE', 'set_up_device_control', {}],
    ['PHONE', 'set_up_device_control', { team: 'ABCDE12345', bundle_prefix: 'com.example' }],
    ['PHONE', 'remove_device_control', {}],
  ]);
  await assert.rejects(changeControl(async () => ({
    type: 'tool', text: 'Declined', isError: true, truncated: false,
  }), device.id, false, '', ''), /Declined/);
});

test('Cancel withdraws only this pending setup and carries no signing arguments', async () => {
  const requests: object[] = [];
  const connection = {
    request: async (build: (requestId: number) => object) => {
      requests.push(build(17 + requests.length));
      return { type: 'tool' as const, text: 'Ready', isError: false, truncated: false };
    },
  };
  const cancel = new AbortController();
  const setup = requestSetup(connection, device.id, { team: 'ABCDE12345' }, cancel.signal);
  cancel.abort();
  await setup;
  assert.deepEqual(requests[1], { type: 'callTool', deviceId: 'PHONE', requestId: 18,
    tool: 'cancel_device_control_setup', argumentsJson: '{"requestId":17}' });
  await assert.rejects(requestSetup(connection, device.id, {}, cancel.signal), { name: 'AbortError' });
  const completed = new AbortController();
  await requestSetup(connection, device.id, {}, completed.signal);
  completed.abort();
  assert.equal(requests.length, 3);
});

test('an explicit lock check can open a device, but a timer cannot renew a session or use a late answer', async () => {
  const calls: unknown[] = [];
  let key: string | null = null;
  const sessions = { controlKey: () => key };
  const call: ControlCall = async (...args) => {
    calls.push(args);
    return { type: 'tool', text: JSON.stringify(live), isError: false, truncated: false };
  };
  await assert.rejects(readControl(call, device.id, sessions), /Open this device/);
  assert.equal(calls.length, 0);
  await readControl(call, device.id, sessions, true);
  assert.deepEqual(calls, [['PHONE', 'get_device_control', { check_lock: true }]]);
  key = 'held';
  const pending = readControl(call, device.id, sessions);
  key = 'new session';
  await assert.rejects(pending, /Open this device/);
});

test('the checklist distinguishes a locked device, unknown lock state and missing Developer Mode', () => {
  assert.deepEqual(controlChecklist(device, false).map(row => row.done), [true, true, true]);
  assert.equal(controlChecklist(device, true)[2].done, false);
  assert.equal(controlChecklist(device)[2].done, undefined);
  assert.equal(controlChecklist({ ...device, state: 'unavailable', unavailabilityReason: 'Developer Mode is off' })[1].done, false);
});
