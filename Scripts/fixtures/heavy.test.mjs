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
})


test('a quick job runs beside a heavy one, within its time', { skip: process.platform !== 'darwin' }, async t => {
    const dir = mkdtempSync(join(tmpdir(), 'tether-heavy-'))
    t.after(() => rmSync(dir, { recursive: true, force: true }))
    const wrapper = fileURLToPath(new URL('../heavy.sh', import.meta.url))
    const env = {
        HOME: dir, PATH: process.env.PATH, TETHER_HEAVY_LOCK: join(dir, 'lock'),
        TETHER_HEAVY_WAIT_SECONDS: '0', TETHER_HEAVY_QUICK_LEVEL: '9',
    }
    const run = (args, more = {}) => spawnSync(wrapper, args,
        { encoding: 'utf8', timeout: 20000, env: { ...env, ...more } })

    const heavy = spawn(wrapper, ['sh', '-c', 'echo started; read line'], { env })
    t.after(() => heavy.kill())
    await new Promise(resolve => heavy.stdout.once('data', resolve))
    assert.equal(run(['--try', 'echo', 'ran']).status, 75, 'the build lock is held')

    const quick = run(['--quick', wrapper, 'sh', '-c', 'echo "$TETHER_HEAVY_HELD"; exit 23'])
    assert.equal(quick.status, 23, quick.stderr)
    assert.equal(quick.stdout, '1\n')

    // Too long: it ends with what it started, and says so.
    const late = run(['--quick', 'sh', '-c', 'sleep 60 & echo $!; wait'], { TETHER_HEAVY_QUICK_SECONDS: '1' })
    assert.equal(late.status, 124)
    assert.match(late.stderr, /run it again without --quick/)
    assert.throws(() => process.kill(Number(late.stdout), 0), { code: 'ESRCH' })

    // Short of memory, it joins the queue of the heavy commands.
    const queued = spawn(wrapper, ['--quick', 'echo', 'ran'], { env: { ...env, TETHER_HEAVY_QUICK_LEVEL: '0' } })
    let printed = ''
    queued.stdout.on('data', data => { printed += data })
    const ended = new Promise(resolve => queued.once('close', resolve))
    await sleep(500)
    assert.equal(printed, '')
    heavy.stdin.end('\n')
    assert.equal(await ended, 0)
    assert.equal(printed, 'ran\n')
    assert.equal(run(['--quick']).status, 64)
})
