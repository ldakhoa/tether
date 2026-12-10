// Checks the pure parts of the stream benchmark's standalone mode (Web/scripts/bench.ts,
// `--standalone`) under Node: its command line, how the daemon is started, reading the pairing
// event from the daemon's JSON Lines, the socket path's length, and the run's checks and report.
// Nothing is started. Run from the repository root:
//
//   node Packages/TetherRemote/Tests/Web/web-bench-standalone.test.ts
//
// Prints one line per check and exits non-zero on a failure.

import assert from 'node:assert/strict';
import {
  UsageError, DEMO_SCENARIOS, SOCKET_PATH_LIMIT, STANDALONE_FRAME_FLOOR, benchLink, daemonArguments,
  instrumentChecks, parseOptions, parsePairingEvent, renderReport, socketPathRefusal,
} from '../../Web/scripts/bench.ts';
import type { ScenarioResult } from '../../Web/scripts/bench.ts';

const checks: Array<{ name: string; body: () => void | Promise<void> }> = [];
const check = (name: string, body: () => void | Promise<void>) => checks.push({ name, body });

const SIMULATOR = '00000000-0000-0000-0000-00000000A001';

const refused = (argv: string[], message: RegExp) =>
  assert.throws(() => parseOptions(argv), (error: unknown) => error instanceof UsageError && message.test(error.message));

check('--standalone runs its one scenario, without the 30 a second check', () => {
  const options = parseOptions(['--standalone', '--seconds', '5']);
  assert.equal(options.standalone, true);
  assert.deepEqual(options.scenarios, ['standalone-drag']);
  assert.equal(options.check30, false);
  assert.equal(options.seconds, 5);
  assert.equal(options.build, true);
  assert.equal(options.buildOnly, false);
});

check('--standalone keeps --no-build and --build-only', () => {
  assert.equal(parseOptions(['--standalone', '--no-build']).build, false);
  assert.equal(parseOptions(['--build-only', '--standalone']).buildOnly, true);
  assert.deepEqual(parseOptions(['--standalone', '--scenarios', 'standalone-drag']).scenarios, ['standalone-drag']);
});

check('without --standalone the demo host is measured as before', () => {
  const options = parseOptions([]);
  assert.equal(options.standalone, undefined);
  assert.ok(!('standalone' in options), 'an ordinary report gains no option');
  assert.deepEqual(options.scenarios, [...DEMO_SCENARIOS]);
  assert.equal(options.check30, true);
});

check('--standalone and the other hosts do not mix', () => {
  refused(['--standalone', '--simulator', SIMULATOR], /one of them/);
  refused(['--standalone', '--scenarios', 'idle'], /idle measure another host/);
  refused(['--standalone', '--scenarios', 'standalone-drag,sim-scroll'], /sim-scroll measure another host/);
  refused(['--standalone', '--duo-screenshots', 'shots'], /development host/);
  refused(['--scenarios', 'standalone-drag'], /pass --standalone/);
  refused(['--simulator', SIMULATOR, '--scenarios', 'standalone-drag'], /pass --standalone/);
});

check('the daemon is started in demo mode on a port, state folder, socket and page of its own', () => {
  assert.deepEqual(daemonArguments(50123, '/tmp/run/state', '/tmp/run/mcp.sock', '/tmp/page'), [
    '--demo', '--web', '--web-port', '50123', '--web-root', '/tmp/page', '--pair',
    '--state-dir', '/tmp/run/state', '--socket', '/tmp/run/mcp.sock', '--detached', '--json',
  ]);
  assert.ok(!daemonArguments(1, 's', 'k', 'w').includes('--keychain'));
});

check('the pairing event is read from the daemon\'s JSON Lines, and other lines are not', () => {
  const output = [
    '{"event":"started","message":"Tether daemon listening on /tmp/run/mcp.sock","socket":"/tmp/run/mcp.sock"}',
    'a warning that is not JSON',
    '',
    'null',
    '7',
    '{"event":"web","message":"Browser UI listening.","url":"http://localhost:50123/"}',
    '{"url":"http:\\/\\/localhost:50123\\/#pair=ABCD-1234","code":"ABCD-1234","event":"pairing","port":"50123","expires_at":"2030-01-01T00:00:00Z","message":"Open it to pair."}',
  ];
  const events = output.map(parsePairingEvent).filter((event) => event !== null);
  assert.deepEqual(events, [{ url: 'http://localhost:50123/#pair=ABCD-1234', code: 'ABCD-1234', port: 50123 }]);
});

check('a pairing event without a link, a code or a usable port is not taken', () => {
  const event = { event: 'pairing', url: 'http://localhost:1/#pair=X', code: 'X', port: '1' };
  assert.ok(parsePairingEvent(JSON.stringify(event)));
  for (const broken of [{ url: undefined }, { url: '' }, { code: undefined }, { code: '' }, { port: undefined }, { port: '0' }, { port: '70000' }, { port: 'x' }]) {
    assert.equal(parsePairingEvent(JSON.stringify({ ...event, ...broken })), null, JSON.stringify(broken));
  }
  // A line cut off in the middle is not an event.
  assert.equal(parsePairingEvent(JSON.stringify(event).slice(0, 30)), null);
});

check('the page is opened from the daemon\'s own link, with the recorder on and the code kept', () => {
  assert.equal(benchLink('http://localhost:50123/#pair=ABCD-1234'), 'http://localhost:50123/?bench#pair=ABCD-1234');
});

check('a socket path that fits is accepted, a longer one is refused with its length', () => {
  assert.equal(socketPathRefusal(`/${'a'.repeat(SOCKET_PATH_LIMIT - 1)}`), null);
  const refusal = socketPathRefusal(`/${'a'.repeat(SOCKET_PATH_LIMIT)}`);
  assert.match(refusal ?? '', /104 bytes/);
  assert.match(refusal ?? '', /TMPDIR/);
  // The limit counts bytes, not characters.
  assert.notEqual(socketPathRefusal(`/${'é'.repeat(52)}`), null);
});

/** A run of the standalone scenario in which the page saw `received` and `presented` frames a second. */
function run(received: number, presented: number, extra: Partial<ScenarioResult> = {}): ScenarioResult {
  return {
    name: 'standalone-drag',
    animate: 0,
    page: { rates: { received, presented } },
    host: null,
    standalone: { live: true, consoleErrors: [] },
    ...extra,
  };
}

const verdicts = (result: ScenarioResult) => instrumentChecks([result]).map((entry) => entry.ok);

check('a live page with frames flowing and a quiet console passes its three checks', () => {
  assert.deepEqual(verdicts(run(STANDALONE_FRAME_FLOOR, STANDALONE_FRAME_FLOOR)), [true, true, true]);
});

check('too few frames received or presented fails the frame check', () => {
  assert.deepEqual(verdicts(run(STANDALONE_FRAME_FLOOR - 1, 60)), [true, false, true]);
  assert.deepEqual(verdicts(run(60, STANDALONE_FRAME_FLOOR - 1)), [true, false, true]);
});

check('console errors fail their check and are named', () => {
  const failed = run(60, 60, { standalone: { live: true, consoleErrors: ['TypeError: broken'] } });
  assert.deepEqual(verdicts(failed), [true, true, false]);
  assert.match(instrumentChecks([failed])[2].detail, /TypeError: broken/);
});

check('a page that never went live fails with the reason, without figures', () => {
  const failed: ScenarioResult = {
    name: 'standalone-drag',
    skipped: 'failed: timed out waiting for the stream to go live',
    standalone: { live: false, consoleErrors: [] },
  };
  assert.deepEqual(verdicts(failed), [false, false, true]);
  assert.match(instrumentChecks([failed])[0].detail, /timed out waiting/);
});

check('the report has the page\'s figures and no host figures', () => {
  const result = run(59, 58);
  const text = renderReport({
    label: '',
    valid: true,
    startedAt: '2030-01-01T00:00:00.000Z',
    environment: { commit: 'abc1234', chrome: 'Chrome', os: 'Darwin' },
    options: {},
    scenarios: [result],
    checks: instrumentChecks([result]),
    limits: [],
  });
  assert.match(text, /standalone-drag/);
  assert.match(text, /received +59\.0\/s/);
  assert.doesNotMatch(text, / source |encoder dropped|bitrate +\d/);
  assert.match(text, /ok {3}the page went live against the daemon/);
});

let failures = 0;
for (const { name, body } of checks) {
  try {
    await body();
    console.log(`ok   ${name}`);
  } catch (error) {
    failures += 1;
    console.log(`FAIL ${name}\n     ${(error as Error).stack?.split('\n').join('\n     ')}`);
  }
}
console.log(`${checks.length - failures} of ${checks.length} checks passed`);
process.exit(failures ? 1 : 0);
