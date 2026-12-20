import assert from 'node:assert/strict'
import { verifyLogin } from './receipt.mjs'

export function checkLogin(isolation, { call, verify }) {
    assert.ok(isolation === 'seed' || isolation === 'verify', 'Wrong Android worker login phase')
    const probe = 'dev.tether.sessionprobe'
    const shell = (...args) => call('shell', ...args)
    assert.ok(shell('pm', 'list', 'packages', probe) === '', 'Login probe already installed')
    assert.ok(/^Success$/m.test(call('install', 'login.apk')), 'Login probe install failed')
    function check(mode, state, granted, clipboard) {
        console.error('worker check: login ' + mode)
        if (clipboard) verify()
        const extra = clipboard ? ['-e', 'clipboard', clipboard === 'checked-empty' ? 'check' : 'seed'] : []
        const result = shell('am', 'instrument', '-w', '-e', 'mode', mode, ...extra, probe + '/.SessionProbe')
        verifyLogin(result, state, granted, clipboard)
    }
    check('fresh', 'empty', false, 'checked-empty')
    if (isolation === 'seed') {
        shell('pm', 'grant', probe, 'android.permission.RECORD_AUDIO')
        shell('pm', 'grant', probe, 'android.permission.ACCESS_COARSE_LOCATION')
        check('login', 'authenticated', true)
        shell('am', 'force-stop', probe)
        check('resume', 'authenticated', true)
        assert.ok(/^Success$/m.test(call('install', '-r', 'login.apk')), 'Login probe reinstall failed')
        check('resume', 'authenticated', true)
        check('fresh', 'inherited', true, 'round-trip')
    }
}
