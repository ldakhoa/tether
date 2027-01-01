import assert from 'node:assert/strict'
import { EventEmitter } from 'node:events'
import test from 'node:test'
import { listening, processClosed } from './fleet-listening.mjs'

function child() {
    const hub = Object.assign(new EventEmitter(), {
        exitCode: null, signalCode: null, errors: '', stderr: new EventEmitter(),
    })
    hub.stderr.on('data', part => { hub.errors += part })
    return hub
}

function detached(hub) {
    assert.equal(hub.stderr.listenerCount('data'), 1)
    assert.deepEqual(hub.eventNames(), [])
}

test('an early child error stays private and cleanup waits for the pipes to close', async () => {
    const hub = child()
    let closed = false
    const done = processClosed(hub).then(() => { closed = true })
    const startup = listening(hub, 500)
    hub.emit('error', new Error('private arguments'))
    await assert.rejects(startup, /^Error: Loopback hub startup failed to spawn after \d+ ms$/)
    assert.equal(closed, false)
    assert.equal(hub.processError, true)
    hub.emit('close')
    await done
    assert.equal(closed, true)
    detached(hub)
})

test('hub readiness uses the complete loopback port, including output received before waiting', async () => {
    const hub = child()
    hub.stderr.emit('data', 'the hub listens on 127.0.0.1:42')
    const pending = listening(hub, 500)
    hub.stderr.emit('data', '567\r\n')
    assert.equal(await pending, '127.0.0.1:42567')
    detached(hub)
    assert.equal(await listening(hub, 500), '127.0.0.1:42567')
    detached(hub)
})

test('hub startup rejects exits and spawn failure without disclosing stderr', async () => {
    for (const reason of ['signal', 'exit', 'error']) {
        const hub = child()
        hub.errors = 'private diagnostic\n'
        const pending = listening(hub, 500)
        if (reason === 'signal') hub.signalCode = 'SIGTERM'
        if (reason === 'exit') hub.exitCode = 2
        hub.emit(reason === 'error' ? 'error' : 'exit', new Error('private path'))
        await assert.rejects(pending, /^Error: Loopback hub startup (terminated by signal|exited with code 2|failed to spawn) after \d+ ms$/)
        detached(hub)
    }
})

test('an unrelated address, invalid port or silent child cannot satisfy readiness', async () => {
    const hub = child()
    const pending = listening(hub, 10)
    for (const address of ['0.0.0.0:4500', '127.0.0.1:0', '127.0.0.1:65536']) {
        hub.stderr.emit('data', 'the hub listens on ' + address + '\n')
    }
    await assert.rejects(pending, /startup timed out/)
    detached(hub)
})
