import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { mkdtempSync, rmSync } from 'node:fs'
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
                    PATH: process.env.PATH, TETHER_HEAVY_LOCK: join(dir, 'lock'),
                    TETHER_HEAVY_WAIT_SECONDS: '0', RUNNER_ENVIRONMENT: runner,
                    GITHUB_ACTIONS: actions, TETHER_HEAVY_INHERIT_PRIORITY: optIn,
                },
            })
            assert.equal(result.trim(), '1 ' + expected)
        }
    })
