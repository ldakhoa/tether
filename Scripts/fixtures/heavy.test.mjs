import assert from 'node:assert/strict'
import { spawn, spawnSync } from 'node:child_process'
import { mkdtempSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import test from 'node:test'
import { setTimeout as sleep } from 'node:timers/promises'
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

test('a command that has to wait says what it waits for', { skip: process.platform !== 'darwin' }, async t => {
    const dir = mkdtempSync(join(tmpdir(), 'tether-heavy-'))
    t.after(() => rmSync(dir, { recursive: true, force: true }))
    const wrapper = fileURLToPath(new URL('../heavy.sh', import.meta.url))
    const env = { HOME: dir, PATH: process.env.PATH, TETHER_HEAVY_LOCK: join(dir, 'lock'), TETHER_HEAVY_WAIT_SECONDS: '0' }
    const options = { encoding: 'utf8', timeout: 20000, env }

    const free = spawnSync(wrapper, ['echo', 'ran'], options)
    assert.equal(free.stdout, 'ran\n')
    assert.equal(free.stderr, '')

    const holder = spawn(wrapper, ['sh', '-c', 'echo started; read line', 'secret-argument'], { env })
    t.after(() => holder.kill())
    await new Promise(resolve => holder.stdout.once('data', resolve))
    const waiter = spawn(wrapper, ['echo', 'ran'], { env })
    let said = ''
    let printed = ''
    waiter.stderr.on('data', data => { said += data })
    waiter.stdout.on('data', data => { printed += data })
    const ended = new Promise(resolve => waiter.once('close', resolve))
    for (let tries = 0; !said && tries < 100; tries++) await sleep(50)
    assert.match(said, /^heavy\.sh: waiting for `sh` in \S+, running for 0 min\.\n/)
    assert.doesNotMatch(said, /secret/)
    assert.equal(printed, '', 'it still waits for the lock')
    holder.stdin.end('\n')
    assert.equal(await ended, 0)
    assert.equal(printed, 'ran\n')

    // With the holder started by --try and nobody else in line, a waiter used to give up.
    const optional = spawn(wrapper, ['--try', 'sh', '-c', 'echo started; read line'], { env })
    t.after(() => optional.kill())
    await new Promise(resolve => optional.stdout.once('data', resolve))
    const second = spawn(wrapper, ['echo', 'secret'], { env })
    let after = ''
    let heard = ''
    second.stderr.on('data', data => { heard += data })
    second.stdout.on('data', data => { after += data })
    const over = new Promise(resolve => second.once('close', resolve))
    for (let tries = 0; !heard && tries < 100; tries++) await sleep(50)
    assert.match(heard, /^heavy\.sh: waiting for `sh` in \S+, running for 0 min\.\n$/)
    await sleep(500)
    assert.equal(second.exitCode, null, 'it waits instead of giving up')

    // The next one hears of the one before it.
    const third = spawn(wrapper, ['true'], { env })
    let line = ''
    third.stderr.on('data', data => { line += data })
    const last = new Promise(resolve => third.once('close', resolve))
    for (let tries = 0; !line.includes('in line') && tries < 100; tries++) await sleep(50)
    assert.match(line, /^heavy\.sh: 1 more in line\.$/m)
    optional.stdin.end('\n')
    assert.equal(await over, 0)
    assert.equal(after, 'secret\n')
    assert.equal(await last, 0)
})
