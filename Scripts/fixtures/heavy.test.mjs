import assert from 'node:assert/strict'
import { spawnSync } from 'node:child_process'
import { mkdtempSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import test from 'node:test'
import { fileURLToPath } from 'node:url'

test('optional checks respect the build lock without joining its queue',
    { skip: process.platform !== 'darwin' }, t => {
        const dir = mkdtempSync(join(tmpdir(), 'tether-heavy-'))
        t.after(() => rmSync(dir, { recursive: true, force: true }))
        const wrapper = fileURLToPath(new URL('../heavy.sh', import.meta.url))
        const lock = join(dir, 'lock')
        const options = {
            encoding: 'utf8', timeout: 5000,
            env: { HOME: dir, PATH: process.env.PATH, TETHER_HEAVY_LOCK: lock, TETHER_HEAVY_WAIT_SECONDS: '0' },
        }
        const busy = spawnSync('/usr/bin/lockf', ['-k', lock, wrapper, '--try', 'echo', 'ran'], options)
        assert.equal(busy.status, 75, busy.stderr)
        assert.equal(busy.stdout, '')

        const nested = spawnSync(wrapper, ['--try', wrapper, '--try', 'sh', '-c',
            'echo "$TETHER_HEAVY_HELD"; exit 23'], options)
        assert.equal(nested.status, 23, nested.stderr)
        assert.equal(nested.stdout, '1\n')
        assert.equal(spawnSync(wrapper, ['--try'], options).status, 64)
    })
