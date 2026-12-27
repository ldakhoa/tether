import assert from 'node:assert/strict'
import { execFileSync, spawnSync } from 'node:child_process'
import { copyFileSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs'
import { getPriority, tmpdir } from 'node:os'
import { join } from 'node:path'
import test from 'node:test'
import { fileURLToPath } from 'node:url'

test('only opted-in GitHub-hosted jobs inherit priority inside the heavy lock',
    { skip: process.platform !== 'darwin' }, t => {
        const dir = mkdtempSync(join(tmpdir(), 'tf-priority-'))
        t.after(() => rmSync(dir, { recursive: true, force: true }))
        const wrapper = fileURLToPath(new URL('../heavy.sh', import.meta.url))
        const priority = getPriority()
        const lowered = Math.min(20, priority + 10)
        for (const [runner, actions, optIn, expected] of [
            ['github-hosted', 'true', '1', priority],
            ['github-hosted', 'true', '0', lowered],
            ['self-hosted', 'true', '1', lowered],
            ['github-hosted', 'false', '1', lowered],
            ['', '', '1', lowered],
        ]) {
            const result = execFileSync(wrapper, [process.execPath, '-e',
                'console.log(process.env.TETHER_HEAVY_HELD, require("node:os").getPriority())'], {
                timeout: 10000, encoding: 'utf8',
                env: {
                    HOME: dir, PATH: process.env.PATH, TETHER_HEAVY_LOCK: join(dir, 'lock'),
                    TETHER_HEAVY_WAIT_SECONDS: '0', RUNNER_ENVIRONMENT: runner,
                    GITHUB_ACTIONS: actions, TETHER_HEAVY_INHERIT_PRIORITY: optIn,
                },
            })
            assert.equal(result.trim(), '1 ' + expected)
        }
    })

test('the private iOS suite observes Simulator memory pressure before starting under both locks',
    { skip: process.platform !== 'darwin' }, t => {
        const dir = mkdtempSync(join(tmpdir(), 'tf-pressure-'))
        t.after(() => rmSync(dir, { recursive: true, force: true }))
        for (const path of ['Scripts/lib', 'build/standalone/bin', 'build/fleet/bin']) {
            mkdirSync(join(dir, path), { recursive: true })
        }
        for (const file of ['test-flow-live.sh', 'heavy.sh', 'lib/cargo-target.sh', 'lib/workspace-rustc.sh']) {
            copyFileSync(new URL('../' + file, import.meta.url), join(dir, 'Scripts', file))
        }
        function script(path, body) {
            writeFileSync(join(dir, path), '#!/bin/sh\n' + body + '\n', { mode: 0o700 })
        }
        for (const binary of ['standalone/bin/tether', 'standalone/bin/tether-daemon', 'fleet/bin/tether-fleet']) {
            script('build/' + binary, 'exit 1')
        }
        // Exercise the two real lock wrappers with synthetic pressure. Stop at
        // the test command and require its failure status to reach the caller.
        script('sysctl', 'if [ -f "$RELIEF" ]; then echo 1; else echo "$PRESSURE"; fi')
        script('sleep', 'echo "wait $1"\nif [ -n "$RELIEF" ]; then touch "$RELIEF"; fi')
        script('node', 'echo "$1 $TETHER_FRAME_MODE $TETHER_SIM_HELD $TETHER_HEAVY_HELD $TETHER_HEAVY_WAIT_SECONDS"\nexit 23')
        for (const [pressure, settings, waits, mode = 'private-suite'] of [
            ['1', {}, 0], ['2', { RELIEF: join(dir, 'ready') }, 1], ['2', { TETHER_SIM_WAIT_SECONDS: '10' }, 2],
            ['2', { TETHER_SIM_WAIT_LEVEL: '4' }, 0],
            ['4', { TETHER_SIM_WAIT_SECONDS: '10' }, 2], ['4', { TETHER_SIM_WAIT_SECONDS: '0' }, 0],
            ['2', { RELIEF: join(dir, 'import-ready') }, 1, 'import-suite'],
        ]) {
            const result = spawnSync('/bin/bash', ['Scripts/test-flow-live.sh', 'ios-' + mode], {
                cwd: dir, timeout: 10000, encoding: 'utf8',
                env: {
                    HOME: dir, PATH: dir + ':/usr/bin:/bin:/usr/sbin:/sbin', TMPDIR: dir, PRESSURE: pressure,
                    TETHER_SIM_LOCK: join(dir, 'sim.lock'), TETHER_HEAVY_LOCK: join(dir, 'heavy.lock'),
                    ...settings,
                },
            })
            assert.equal(result.status, 23, result.stderr)
            const limit = settings.TETHER_SIM_WAIT_SECONDS ?? '300'
            assert.equal(result.stdout, 'wait 5\n'.repeat(waits) + '--test ' + mode + ' 1 1 ' + limit + '\n')
        }
    })
