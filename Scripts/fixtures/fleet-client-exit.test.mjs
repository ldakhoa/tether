import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { test } from 'node:test';
import { watchMcpExit } from './fleet-client-exercises.mjs';
import { token, variable } from './fleet-client-exercises.ts';

function fake(t, onEnd, env = {}, deadline) {
  const child = spawn(process.execPath, ['-e', `
    process.stdin.once('end', () => { ${onEnd} });
    process.stdin.resume();
    process.stdout.write('ready\\n');
  `], { env });
  t.after(() => {
    if (child.exitCode === null && child.signalCode === null) child.kill('SIGKILL');
  });
  return { child, stop: watchMcpExit(child, deadline) };
}

test('MCP shutdown sends EOF and requires a successful exit', { timeout: 15000 }, async t => {
  const healthy = fake(t, 'process.stderr.write("closed");');
  await healthy.stop();
  assert.equal(healthy.child.exitCode, 0);
  const failed = fake(t, 'process.exitCode = 2;');
  await assert.rejects(failed.stop(), /exit/i);
  assert.equal(failed.child.exitCode, 2);
});

test('private output after EOF fails without echoing it', { timeout: 15000 }, async t => {
  for (const [channel, value] of [['stderr', token], ['stdout', variable]]) {
    const { stop } = fake(t, `
      const stream = process[process.env.CHANNEL];
      stream.write(process.env.VALUE.slice(0, 5));
      setImmediate(() => stream.write(process.env.VALUE.slice(5)));
    `, { CHANNEL: channel, VALUE: value });
    await assert.rejects(stop(), error => {
      assert(!error.stack.includes(value), 'The diagnostic repeated a private value.');
      assert.match(error.message, /private value/);
      return true;
    });
  }
});

test('MCP shutdown terminates a process that stays open after EOF', { timeout: 10000 }, async t => {
  const { child, stop } = fake(t, 'setInterval(() => {}, 1000);', {}, 100);
  const closed = once(child, 'close');
  await once(child.stdout, 'data');
  await assert.rejects(stop(), /deadline/i);
  assert.deepEqual(await closed, [null, 'SIGKILL']);
});
