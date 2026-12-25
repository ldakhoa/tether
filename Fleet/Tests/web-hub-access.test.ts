import assert from 'node:assert/strict';
import { test } from 'node:test';
import { accessPlan, accessTasks } from '../Web/src/hubAccess.ts';

test('certificate operations use separate local files with an optional public CA', () => {
  const pair = { chain: '/Hồ sơ/chain.pem', key: '/keys/key.pem' };
  const files = "'/Hồ sơ/chain.pem' '/keys/key.pem'";
  assert.equal(accessPlan('import', pair).change, 'tether-hub access import ' + files);
  const replace = accessPlan('replace', { ...pair, ca: '/ca.pem' });
  assert.equal(replace.change, 'tether-hub access replace ' + files + " '/ca.pem'");
  assert.equal(accessPlan('import', { chain: pair.chain }).missing, 'key');
  assert.equal(accessPlan('replace', { ...pair, ca: pair.key }).field, 'ca');
});

test('publishing and removing a record first offer a preview and leave confirmation to the operator', () => {
  for (const action of ['publish', 'remove']) {
    const plan = accessPlan(action, { dns: '/etc/dns.json' });
    const verb = action === 'remove' ? 'publish-address --remove' : 'publish-address';
    assert.equal(plan.change, 'tether-hub access ' + verb + " '/etc/dns.json'");
    assert.equal(plan.check, plan.change + ' --dry-run');
  }
});

test('HTTPS task selection limits the arguments and shows a warning for each change', () => {
  const paths = { chain: '/chain', key: '/key', dns: '/dns', tunnel: '/tunnel' };
  for (const [name, task] of accessTasks) {
    const result = accessPlan(name, paths);
    assert.ok(result.check || result.change);
    if (result.change) assert.ok(task.warning);
    if (task.files.length) assert.equal(accessPlan(name, {}).change, undefined);
  }
  assert.equal(accessPlan('trial', paths).change, "tether-hub access issue --staging '/dns'");
  assert.equal(accessPlan('issue', paths).check, "tether-hub access dns-check '/dns' --json");
  assert.equal(accessPlan('renew', paths).change, "tether-hub access renew '/dns'");
  assert.equal(accessPlan('tunnel', paths).check, "tether-hub access tunnel-check '/tunnel'");
  assert.equal(accessPlan('rollback', paths).check, 'tether-hub access status --json');
  assert.equal(accessPlan('resume', paths).change, 'tether-hub access resume');
});

test('unrecognized tasks and invalid files never offer a command', () => {
  for (const dns of ['file.json', '../dns', '/a/../b', '/dns/', '/dns\n', "/a'b", '/one;two', '/bad//name']) {
    const plan = accessPlan('issue', { dns });
    assert.equal(plan.field, 'dns');
    assert.equal(plan.check, undefined);
    assert.equal(plan.change, undefined);
  }
  assert.ok(accessPlan('unavailable', {}).error);
});
