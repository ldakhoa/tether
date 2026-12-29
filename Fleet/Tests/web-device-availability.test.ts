import assert from 'node:assert/strict';
import { test } from 'node:test';
import { availabilityPath, deviceEvidence, slotSummary, systemAdvice } from '../Web/src/deviceAvailability.ts';

test('a member can explain a request without naming a token or creating a booking', () => {
  const data = new FormData();
  assert.equal(availabilityPath('devices', data), '/api/account/devices/explain');
  data.append('model', ' Test & One ');
  data.append('tag', '  ');
  data.append('pool', 'phones');
  data.append('require', 'abi=arm64,form=phone');
  data.append('sessionId', 'id?#');
  data.append('tokenId', 'private');
  data.append('model', 'duplicate');
  assert.equal(availabilityPath('devices', data),
    '/api/account/devices/explain?model=Test+%26+One&pool=phones&require=abi%3Darm64%2Cform%3Dphone&sessionId=id%3F%23');
  assert.equal(availabilityPath('catalog', data), '/api/account/catalog?model=Test+%26+One&pool=phones&require=abi%3Darm64%2Cform%3Dphone');
  assert.equal(availabilityPath('saved', data), '/api/account/baselines');
});

test('the location requirement stays with the other traits on both read-only paths', () => {
  const data = new FormData();
  data.set('deviceLocation', 'eu');
  data.set('require', 'tag=ci');
  for (const view of ['devices', 'catalog'] as const) {
    const query = () => new URLSearchParams(availabilityPath(view, data).split('?')[1]);
    assert.equal(query().get('require'), 'tag=ci,device_location=eu');
    data.set('require', 'device_location=us');
    assert.equal(query().get('require'), 'device_location=us,device_location=eu');
    data.set('require', 'tag=ci');
  }
  assert.ok(deviceEvidence({ declared: { device_location: 'us' } }).includes('Device location · US (operator)'));
  const evidence = deviceEvidence({ requirements: {
    device_location: { actual: 'eu', source: 'operator', stale: true },
    egress: { actual: 'system_proxy', source: 'connector', supported: false },
  } });
  assert.ok(evidence.includes('device_location · eu (operator) · Stale'));
  assert.ok(evidence.includes('egress · system_proxy (connector) · Unsupported request'));
});

test('only a selected device token ID narrows the availability report and has its own limits', () => {
  const data = new FormData();
  data.set('tokenId', 'ignored');
  data.set('platform', 'android');
  assert.equal(availabilityPath('devices', data, 'a&b'), '/api/account/devices/explain?tokenId=a%26b&platform=android');
  assert.equal(availabilityPath('catalog', data, 'a&b'), '/api/account/catalog?platform=android');
  assert.equal(availabilityPath('saved', data, 'a&b'), '/api/account/baselines');
  assert.equal(slotSummary({ held: 1, waiting: 2, left: 0 }), '1 held · 2 waiting · 0 more allowed');
  assert.equal(slotSummary({ held: 0, waiting: 0, left: null }), '0 held · 0 waiting');
});

test('unknown measurements stay unknown and a conflicting trait shows both sources', () => {
  assert.equal(deviceEvidence({}).filter(value => value?.includes('Not measured')).length, 3);
  const evidence = deviceEvidence({ tags: ['ci', 'demo'], tagSources: { ci: ['mac', 'hub'] },
    traits: { form: 'phone', abi: ['arm64'] }, conflicts: ['form'],
    requirements: { form: { actual: 'phone', source: 'connector', declared: 'tablet' } } });
  assert.ok(evidence.includes('ci · mac + hub'));
  assert.ok(evidence.includes('demo · mac'));
  assert.ok(evidence.includes('form · phone (connector) · Declared tablet'));
  assert.ok(evidence.includes('Conflicting values for form'));
});

test('an install blocked by the pool is distinct from an allowed download', () => {
  const system = { platform: 'android', version: '35', tag: 'google_apis', macs: 1 };
  assert.match(systemAdvice({ ...system, missing: 'pool' }), /cannot.*pool’s download/);
  assert.match(systemAdvice({ ...system, missing: null }), /google_apis can be installed for a booking/);
});
