import assert from 'node:assert/strict'
import { spawn, spawnSync } from 'node:child_process'
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs'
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


test('a quick job runs beside a heavy one, within its time', { skip: process.platform !== 'darwin' }, async t => {
    const dir = mkdtempSync(join(tmpdir(), 'tether-heavy-'))
    t.after(() => rmSync(dir, { recursive: true, force: true }))
    const wrapper = fileURLToPath(new URL('../heavy.sh', import.meta.url))
    // Stand-ins for the tools, which run the shell command in $JOB.
    for (const tool of ['cargo', 'swift', 'node']) {
        writeFileSync(join(dir, tool), '#!/bin/sh\neval "$JOB"\n', { mode: 0o755 })
    }
    const env = {
        HOME: dir, PATH: `${dir}:${process.env.PATH}`, TETHER_HEAVY_LOCK: join(dir, 'lock'), JOB: 'echo ran',
        TETHER_HEAVY_WAIT_SECONDS: '0', TETHER_HEAVY_QUICK_LEVEL: '9',
    }
    const run = (args, more = {}) => spawnSync(wrapper, args,
        { encoding: 'utf8', timeout: 20000, env: { ...env, ...more } })

    const heavy = spawn(wrapper, ['sh', '-c', 'echo started; read line'], { env })
    t.after(() => heavy.kill())
    await new Promise(resolve => heavy.stdout.once('data', resolve))
    assert.equal(run(['--try', 'echo', 'ran']).status, 75, 'the build lock is held')

    const quick = run(['--quick', 'swift', 'test', '-j', '4', '--filter', 'name'],
        { JOB: 'echo "$TETHER_HEAVY_HELD $CARGO_BUILD_JOBS"; exit 23' })
    assert.equal(quick.status, 23, quick.stderr)
    assert.equal(quick.stdout, '1 4\n')
    assert.equal(run(['--quick', 'cargo', 'test', '-p', 'one', '--lib', 'name', '--', '--test']).stdout, 'ran\n')
    for (const line of [
        'swift test -j 4 --parallel', 'swift test', 'swift build -j 32', 'cargo check -j8', 'cargo check -vj8',
        'cargo check --jobs=default', 'cargo check -j -1', 'node --test', 'node --test --test-concurrency=16',
    ]) {
        assert.equal(run(['--quick', ...line.split(' ')]).status, 64, line)
    }
    for (const line of ['swift build --jobs 4', 'cargo check -vj4', 'cargo check -j=2', 'node --test --test-concurrency=4']) {
        assert.equal(run(['--quick', ...line.split(' ')]).stdout, 'ran\n', line)
    }
    assert.equal(run(['--quick', '--try', 'cargo', 'check']).status, 64)
    assert.equal(run(['--quick', 'cargo', 'check'], { TETHER_HEAVY_QUICK_SECONDS: '2m' }).status, 64)

    // What a quick job starts through the wrapper is held to the same list, and does not wait.
    const nested = run(['--quick', 'cargo', 'check'], { JOB: `JOB='echo ran' ${wrapper} cargo check; ${wrapper} sh -c 'echo no'` })
    assert.equal(nested.stdout, 'ran\n')
    assert.equal(nested.status, 64)
    assert.equal(run(['--quick', 'cargo', 'check'], { JOB: `${wrapper} swift build -j 32` }).status, 64)

    // Too long: it ends with what it started, also in a process group of its own.
    const late = run(['--quick', 'cargo', 'check'], {
        TETHER_HEAVY_QUICK_SECONDS: '4',
        JOB: 'sleep 60 & echo $!; /usr/bin/perl -e \'setpgrp(0, 0); $| = 1; print "$$\\n"; sleep 60\' & wait',
    })
    assert.equal(late.status, 124)
    assert.match(late.stderr, /run it again without --quick/)
    const started = late.stdout.trim().split('\n').map(Number)
    assert.equal(started.length, 2)
    for (const pid of started) assert.throws(() => process.kill(pid, 0), { code: 'ESRCH' })

    // Nor does it outlive a wrapper that is killed with its whole process group.
    const killed = spawn(wrapper, ['--quick', 'cargo', 'check'], { env: { ...env, JOB: 'echo $$; exec sleep 60' }, detached: true })
    const orphan = Number(await new Promise(resolve => killed.stdout.once('data', resolve)))
    process.kill(-killed.pid, 'SIGKILL')
    const lives = () => { try { return process.kill(orphan, 0) } catch { return false } }
    for (let tries = 0; lives() && tries < 100; tries++) await sleep(100)
    assert.equal(lives(), false)

    // A test that may start a built program, any other command, and a Mac short of memory: all wait.
    const queued = [
        [['cargo', 'test', 'name']], [['cargo', 'test', '--lib', '--test', 'cli']], [['cargo', 'build']],
        [['sh', '-c', 'echo ran']], [['swift', 'test'], { TETHER_HEAVY_QUICK_LEVEL: '0' }],
    ].map(([args, more = {}]) => {
        const child = spawn(wrapper, ['--quick', ...args], { env: { ...env, ...more } })
        const job = { args, printed: '', ended: new Promise(resolve => child.once('close', resolve)) }
        child.stdout.on('data', data => { job.printed += data })
        return job
    })
    await sleep(1000)
    for (const job of queued) assert.equal(job.printed, '', job.args.join(' '))
    heavy.stdin.end('\n')
    for (const job of queued) {
        assert.equal(await job.ended, 0, job.args.join(' '))
        assert.equal(job.printed, 'ran\n')
    }
    assert.equal(run(['--quick']).status, 64)

    // The Cargo cache is not trimmed while a quick job uses it.
    const quickJob = spawn(wrapper, ['--quick', 'cargo', 'check'], { env: { ...env, JOB: 'echo started; read line' } })
    t.after(() => quickJob.kill())
    await new Promise(resolve => quickJob.stdout.once('data', resolve))
    const trimming = spawn(wrapper, ['echo', 'ran'], { env: { ...env, TETHER_HEAVY_FREE_GB: '999999' } })
    let after = ''
    trimming.stdout.on('data', data => { after += data })
    const over = new Promise(resolve => trimming.once('close', resolve))
    await sleep(1000)
    assert.equal(after, '')
    quickJob.stdin.end('\n')
    assert.equal(await over, 0)
    assert.equal(after, 'ran\n')

    // Neither lane starts anything beside a command that asked to be alone.
    const alone = spawn(wrapper, ['--alone', 'sh', '-c', 'echo started; read line; exit 5'], { env })
    t.after(() => alone.kill())
    await new Promise(resolve => alone.stdout.once('data', resolve))
    const beside = spawn(wrapper, ['--quick', 'cargo', 'check'], { env })
    let done = ''
    let told = ''
    beside.stdout.on('data', data => { done += data })
    beside.stderr.on('data', data => { told += data })
    const finished = new Promise(resolve => beside.once('close', resolve))
    for (let tries = 0; !told && tries < 100; tries++) await sleep(50)
    assert.match(told, /waiting for another quick job/)
    await sleep(300)
    assert.equal(done, '')
    const left = new Promise(resolve => alone.once('close', resolve))
    alone.stdin.end('\n')
    assert.equal(await left, 5)
    assert.equal(await finished, 0)
    assert.equal(done, 'ran\n')
})
