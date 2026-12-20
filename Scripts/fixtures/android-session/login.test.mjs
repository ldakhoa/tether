import assert from 'node:assert/strict'
import test from 'node:test'
import { checkLogin } from './login.mjs'

function fixture({ failClipboard, status = 'unexpected', refuseVerification = 0 } = {}) {
    const calls = []
    let installed = false
    let loggedIn = false
    let checked = 0
    return {
        calls,
        verify() {
            calls.push('verify target')
            if (++checked === refuseVerification) throw new Error('target changed')
        },
        call(...args) {
            if (args[0] === 'install') {
                installed = true
                return 'Performing Streamed Install\nSuccess'
            }
            assert.equal(args[0], 'shell')
            if (args[1] === 'pm' && args[2] === 'list') {
                assert.equal(installed, false)
                return ''
            }
            if (args[2] !== 'instrument') return ''
            const mode = args[6]
            const clipboard = args[7] === '-e' && args[8] === 'clipboard' ? args[9] : undefined
            assert.equal(args.at(-1), 'dev.tether.sessionprobe/.SessionProbe')
            if (clipboard) assert.equal(calls.at(-1), 'verify target')
            calls.push([mode, clipboard].filter(Boolean).join(' '))
            if (mode === 'login') loggedIn = true
            const session = loggedIn ? mode === 'fresh' ? 'inherited' : 'authenticated' : 'empty'
            const fields = { session, cookie: loggedIn ? 'authenticated' : 'empty', microphone: loggedIn, location: loggedIn }
            if (clipboard) fields.clipboard = failClipboard === clipboard ? status :
                clipboard === 'check' ? 'checked-empty' : 'round-trip'
            return Object.entries(fields).map(([key, value]) => 'INSTRUMENTATION_RESULT: ' + key + '=' + value)
                .concat('INSTRUMENTATION_CODE: -1').join('\n')
        },
    }
}

test('both leases prove clipboard access and only the first leaves a marker behind', () => {
    const first = fixture()
    checkLogin('seed', first)
    assert.deepEqual(first.calls, ['verify target', 'fresh check', 'login', 'resume', 'resume', 'verify target', 'fresh seed'])
    const second = fixture()
    checkLogin('verify', second)
    assert.deepEqual(second.calls, ['verify target', 'fresh check'])
})

test('a dirty clipboard or a changed target stops the login phase', () => {
    for (const phase of ['seed', 'verify']) {
        const dirty = fixture({ failClipboard: 'check' })
        assert.throws(() => checkLogin(phase, dirty), /Unexpected login probe clipboard/)
        assert.deepEqual(dirty.calls, ['verify target', 'fresh check'])
    }
    const changed = fixture({ refuseVerification: 2 })
    assert.throws(() => checkLogin('seed', changed), /target changed/)
    assert.equal(changed.calls.at(-1), 'verify target')
    assert.ok(!changed.calls.includes('fresh seed'))
})

test('both jobs require a positive clipboard control after observing absence', () => {
    for (const phase of ['seed', 'verify']) {
        for (const status of ['empty', 'unavailable', 'mismatch', 'unexpected']) {
            const guest = fixture({ failClipboard: 'check', status })
            assert.throws(() => checkLogin(phase, guest), /Unexpected login probe clipboard/)
            assert.deepEqual(guest.calls, ['verify target', 'fresh check'])
        }
    }
})
