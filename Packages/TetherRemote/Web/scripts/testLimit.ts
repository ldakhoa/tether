// A time limit for each test file, loaded into every file's process by `pnpm run test`
// (`node --test --import ./scripts/testLimit.ts`). A file that does not end, whether a test waits
// for something that never comes, a socket or server is still open, or a loop never returns, is
// killed and counts as failed. Node's own --test-timeout ends none of these.
//
// The clock runs in a worker thread, so a busy main thread cannot hold it up, and the worker does
// not keep a finished file alive. TETHER_TEST_FILE_SECONDS changes the limit.

import { Worker } from 'node:worker_threads';

const DEFAULT_SECONDS = 120;

// `--import` reaches the test runner's own process too, which may take as long as it needs.
if (process.env.NODE_TEST_CONTEXT) {
  const seconds = Number(process.env.TETHER_TEST_FILE_SECONDS) || DEFAULT_SECONDS;
  new Worker(`
    const { workerData } = require('node:worker_threads');
    setTimeout(() => {
      require('node:fs').writeSync(2, workerData.message);
      process.kill(process.pid, 'SIGKILL');
    }, workerData.seconds * 1000);
  `, {
    eval: true,
    execArgv: [],
    workerData: { seconds, message: `${process.argv[1]} did not end within ${seconds} s: killed\n` },
  }).unref();
}
