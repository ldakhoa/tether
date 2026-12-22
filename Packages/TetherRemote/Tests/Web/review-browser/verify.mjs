#!/usr/bin/env node
// Local Node verification for the opt-in mounted review browser suite (no browser or server).

import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import {
  RESULT_ELEMENT_ID,
  RESULT_MESSAGE_TYPE,
  SCENARIO_GROUPS,
  SCENARIO_NAMES,
  evaluateRunAllResults,
  validateScenarioRegistry,
} from './manifest.mjs';

const HERE = dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = resolve(HERE, '../../../../..');
const WEB_DIR = resolve(REPO_ROOT, 'Packages/TetherRemote/Web');
const PROD_WEB_DIR = resolve(REPO_ROOT, 'Packages/TetherRemote/Sources/TetherRemoteHost/Web');
const BUILD_SCRIPT = join(HERE, 'build.mjs');

function runCli(args) {
  try {
    return {
      status: 0,
      stdout: execFileSync(process.execPath, [BUILD_SCRIPT, ...args], {
        cwd: REPO_ROOT, encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'],
      }),
      stderr: '',
    };
  } catch (err) {
    return { status: err.status ?? 1, stdout: String(err.stdout ?? ''), stderr: String(err.stderr ?? '') };
  }
}

const checks = [];
const check = (name, fn) => { fn(); checks.push({ name, ok: true }); };
const passRows = (names = SCENARIO_NAMES) => names.map((name) => ({
  suite: 'review-browser', mode: 'single', case: name, ok: true, error: null,
  durationMs: 4, calls: [['list_reviews', null]], uncaughtErrors: [],
}));

const tempRoot = mkdtempSync(join(tmpdir(), 'tether-review-browser-verify-'));
try {
  check('manifest registers 39 unique scenarios (12 core, 8 extended, 7 owner, 12 requests)', () => {
    assert.equal(SCENARIO_NAMES.length, 39);
    assert.equal(new Set(SCENARIO_NAMES).size, 39);
    assert.equal(SCENARIO_GROUPS.core.length, 12);
    assert.equal(SCENARIO_GROUPS.extended.length, 8);
    assert.equal(SCENARIO_GROUPS.owner.length, 7);
    assert.equal(SCENARIO_GROUPS.requests.length, 12);
    assert.equal(validateScenarioRegistry(SCENARIO_NAMES).ok, true);
    assert.equal(validateScenarioRegistry(SCENARIO_NAMES.slice(1)).ok, false);
    assert.equal(validateScenarioRegistry([...SCENARIO_NAMES, SCENARIO_NAMES[0]]).ok, false);
  });

  check('evaluateRunAllResults accepts complete 39/39 green rows and rejects missing/duplicate/invalid rows', () => {
    const ok = evaluateRunAllResults({ results: passRows(), durationMs: 120 });
    assert.equal(ok.ok, true);
    assert.equal(ok.coverageComplete, true);
    assert.equal(ok.passedCount, 39);

    const missing = evaluateRunAllResults({ results: passRows(SCENARIO_NAMES.slice(0, 38)) });
    assert.equal(missing.ok, false);
    assert.equal(missing.coverageComplete, false);
    assert.equal(missing.missingCases.length, 1);

    const dup = evaluateRunAllResults({ results: passRows([...SCENARIO_NAMES, 'visible']) });
    assert.equal(dup.ok, false);
    assert.equal(dup.coverageComplete, false);
    assert.deepEqual(dup.duplicateCases, ['visible']);

    const extra = evaluateRunAllResults({ results: passRows([...SCENARIO_NAMES, 'bogus']) });
    assert.equal(extra.ok, false);
    assert.deepEqual(extra.unexpectedCases, ['bogus']);

    const uncaught = evaluateRunAllResults({
      results: [{ case: 'visible', ok: true, uncaughtErrors: ['boom'] }, ...passRows(SCENARIO_NAMES.slice(1))],
    });
    assert.equal(uncaught.ok, false);
    assert.deepEqual(uncaught.failedCases, ['visible']);

    const suiteErr = evaluateRunAllResults({ results: passRows(), suiteErrors: ['bootstrap failed'] });
    assert.equal(suiteErr.ok, false);
  });

  const demoOut = join(tempRoot, 'demo-out');
  const prodBefore = existsSync(PROD_WEB_DIR);
  check('build creates a new static demo directory with manifest, all 39 cases, and single shared modules', () => {
    const res = runCli(['--out', demoOut, '--quiet']);
    assert.equal(res.status, 0, res.stderr);
    const summary = JSON.parse(res.stdout);
    assert.equal(summary.ok, true);
    assert.equal(summary.caseCount, 39);
    assert.equal(existsSync(join(demoOut, 'index.html')), true);
    const manifest = JSON.parse(readFileSync(join(demoOut, 'manifest.json'), 'utf8'));
    assert.deepEqual(manifest.expectedCases, [...SCENARIO_NAMES]);
    const js = manifest.assets.filter((a) => a.path.endsWith('.js'))
      .map((a) => readFileSync(join(demoOut, a.path), 'utf8')).join('\n');
    assert.ok(js.includes(RESULT_ELEMENT_ID) && js.includes(RESULT_MESSAGE_TYPE));
    for (const name of SCENARIO_NAMES) assert.ok(js.includes(name), `missing ${name}`);
    assert.equal(existsSync(PROD_WEB_DIR), prodBefore);
  });

  check('build refuses missing --out, unknown flags, and conflicting modes', () => {
    assert.notEqual(runCli([]).status, 0);
    assert.notEqual(runCli(['--unknown']).status, 0);
    assert.notEqual(runCli(['--out']).status, 0);
    assert.notEqual(runCli(['--out', join(tempRoot, 'conflict'), '--verify-results', join(tempRoot, 'x.json')]).status, 0);
  });

  check('build refuses non-empty destination and preserves sentinel file untouched', () => {
    const occupied = join(tempRoot, 'occupied');
    const sentinel = join(occupied, 'SENTINEL.txt');
    mkdirSync(occupied);
    writeFileSync(sentinel, 'do-not-delete', 'utf8');
    const res = runCli(['--out', occupied]);
    assert.notEqual(res.status, 0);
    assert.match(res.stderr, /Refusing existing or linked output path/);
    assert.equal(readFileSync(sentinel, 'utf8'), 'do-not-delete');
  });

  check('build refuses existing empty directory, regular file, and valid or broken symlinks', () => {
    const emptyDir = join(tempRoot, 'empty-dir');
    mkdirSync(emptyDir);
    assert.notEqual(runCli(['--out', emptyDir]).status, 0);

    const filePath = join(tempRoot, 'plain-file');
    writeFileSync(filePath, 'keep', 'utf8');
    assert.notEqual(runCli(['--out', filePath]).status, 0);
    assert.equal(readFileSync(filePath, 'utf8'), 'keep');

    const linkTarget = join(tempRoot, 'link-target');
    mkdirSync(linkTarget);
    writeFileSync(join(linkTarget, 'KEEP'), 'safe', 'utf8');
    const validLink = join(tempRoot, 'valid-link');
    symlinkSync(linkTarget, validLink);
    assert.notEqual(runCli(['--out', validLink]).status, 0);
    assert.equal(readFileSync(join(linkTarget, 'KEEP'), 'utf8'), 'safe');

    const brokenLink = join(tempRoot, 'broken-link');
    symlinkSync(join(tempRoot, 'nonexistent'), brokenLink);
    assert.notEqual(runCli(['--out', brokenLink]).status, 0);
  });

  check('build refuses symlinked parent/ancestor and missing parent directories', () => {
    const realParent = join(tempRoot, 'real-parent');
    mkdirSync(join(realParent, 'sub'), { recursive: true });
    const linkedParent = join(tempRoot, 'linked-parent');
    symlinkSync(realParent, linkedParent);
    for (const target of [join(linkedParent, 'new-out'), join(linkedParent, 'sub', 'new-out')]) {
      const res = runCli(['--out', target]);
      assert.notEqual(res.status, 0);
      assert.match(res.stderr, /Refusing symlinked parent directory/);
    }
    assert.equal(existsSync(join(realParent, 'new-out')), false);
    assert.equal(existsSync(join(realParent, 'sub', 'new-out')), false);

    const missingParent = runCli(['--out', join(tempRoot, 'missing-parent', 'new-out')]);
    assert.notEqual(missingParent.status, 0);
    assert.match(missingParent.stderr, /Parent directory does not exist/);
  });

  check('build refuses production, regular demo, source, and test paths', () => {
    for (const target of [
      PROD_WEB_DIR,
      join(PROD_WEB_DIR, 'sub'),
      resolve(REPO_ROOT, 'build/web-demo'),
      join(WEB_DIR, 'new-out'),
      join(HERE, 'new-out'),
      REPO_ROOT,
    ]) {
      const res = runCli(['--out', target]);
      assert.notEqual(res.status, 0, `expected refusal for ${target}`);
    }
  });

  check('build fails visibly on missing Vite, missing src/pkg, and missing bootstrap anchor', () => {
    const noVite = join(tempRoot, 'web-no-vite');
    mkdirSync(join(noVite, 'src'), { recursive: true });
    cpSync(join(WEB_DIR, 'src/main.tsx'), join(noVite, 'src/main.tsx'));
    assert.match(runCli(['--out', join(tempRoot, 'o1'), '--web-dir', noVite]).stderr, /Missing Vite/);
    assert.equal(existsSync(join(tempRoot, 'o1')), false);

    const noPkg = join(tempRoot, 'web-no-pkg');
    const copyWeb = (dest, extras = []) => {
      for (const rel of [
        'node_modules/vite/dist/node/index.js', 'demo.html', 'vite.config.ts',
        'src/main.tsx', 'src/demo/main.tsx', 'src/demo/client.ts',
        'src/demo/screens.ts', 'src/lib/connection.ts', 'src/components/Sessions.tsx', ...extras,
      ]) {
        mkdirSync(dirname(join(dest, rel)), { recursive: true });
        cpSync(join(WEB_DIR, rel), join(dest, rel), { recursive: true });
      }
    };
    copyWeb(noPkg);
    assert.match(runCli(['--out', join(tempRoot, 'o2'), '--web-dir', noPkg]).stderr, /WebAssembly/);

    const badAnchor = join(tempRoot, 'web-bad-anchor');
    copyWeb(badAnchor, ['src/pkg']);
    writeFileSync(join(badAnchor, 'src/main.tsx'), 'export const broken = true;\n', 'utf8');
    assert.match(runCli(['--out', join(tempRoot, 'o3'), '--web-dir', badAnchor]).stderr, /Bootstrap anchor/);
  });

  check('--verify-results accepts valid 39/39 evidence and rejects missing, duplicate, malformed, and invalid coverage', () => {
    const write = (name, obj) => {
      const p = join(tempRoot, name);
      writeFileSync(p, typeof obj === 'string' ? obj : JSON.stringify(obj), 'utf8');
      return p;
    };
    const good = evaluateRunAllResults({ results: passRows(), durationMs: 250 });
    assert.equal(runCli(['--verify-results', write('good.json', good)]).status, 0);
    assert.notEqual(runCli(['--verify-results', join(tempRoot, 'absent.json')]).status, 0);
    assert.notEqual(runCli(['--verify-results', write('bad.json', '{bad')]).status, 0);

    const missingForged = { ...evaluateRunAllResults({ results: passRows(SCENARIO_NAMES.slice(0, 38)) }), ok: true, coverageComplete: true };
    assert.match(runCli(['--verify-results', write('missing.json', missingForged)]).stderr, /Incomplete coverage/);

    const dupForged = { ...evaluateRunAllResults({ results: passRows([...SCENARIO_NAMES.slice(0, 38), 'visible']) }), ok: true, coverageComplete: true };
    assert.match(runCli(['--verify-results', write('dup.json', dupForged)]).stderr, /Duplicate scenarios/);

    const badCoverage = { ...good, coverageComplete: false };
    assert.notEqual(runCli(['--verify-results', write('cov.json', badCoverage)]).status, 0);

    const badCount = { ...good, passedCount: 38 };
    assert.notEqual(runCli(['--verify-results', write('count.json', badCount)]).status, 0);

    const single = good.results[0];
    assert.equal(runCli(['--verify-results', write('one.json', single)]).status, 0);
    for (const change of [
      { failedCount: 1 }, { failedCases: [single.case] }, { executedCases: [] },
      { suiteErrors: 'aborted' }, { error: 'aborted' }, { durationMs: -1 },
    ]) {
      const file = write('bad-summary.json', { ...good, ...change });
      assert.notEqual(runCli(['--verify-results', file]).status, 0, JSON.stringify(change));
    }
    for (const change of [
      { error: 'aborted' }, { uncaughtErrors: 'aborted' }, { calls: [] },
      { calls: [['unexpected', null]] }, { durationMs: null }, { mode: 'other' },
    ]) {
      const row = { ...single, ...change };
      const all = { ...good, results: [row, ...good.results.slice(1)] };
      for (const payload of [row, all]) {
        const file = write('bad-row.json', payload);
        assert.notEqual(runCli(['--verify-results', file]).status, 0, JSON.stringify(change));
      }
    }

    const failed = evaluateRunAllResults({ results: [{ case: 'visible', ok: false, error: 'fail' }, ...passRows(SCENARIO_NAMES.slice(1))] });
    assert.match(runCli(['--verify-results', write('failed.json', failed)]).stderr, /Failed scenarios/);
  });

  console.log(JSON.stringify({ ok: true, verifiedChecks: checks.length, scenarioCount: SCENARIO_NAMES.length, checks }, null, 2));
} finally {
  rmSync(tempRoot, { recursive: true, force: true });
}
