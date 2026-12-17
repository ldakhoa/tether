import assert from 'node:assert/strict'
import test from 'node:test'
import { verifyLogin } from './receipt.mjs'

const fresh = [
    'INSTRUMENTATION_RESULT: session=empty',
    'INSTRUMENTATION_RESULT: cookie=empty',
    'INSTRUMENTATION_RESULT: microphone=false',
    'INSTRUMENTATION_RESULT: location=false',
    'INSTRUMENTATION_CODE: -1',
].join('\r\n')

test('login requires a clean cookie on first use and a retained cookie even on the inherited-state check', () => {
    verifyLogin(fresh, 'empty', false)
    const loggedIn = fresh.replaceAll('empty', 'authenticated').replaceAll('false', 'true')
    verifyLogin(loggedIn, 'authenticated', true)
    const inherited = loggedIn.replace('session=authenticated', 'session=inherited')
    verifyLogin(inherited, 'inherited', true)
    assert.throws(() => verifyLogin(inherited.replace('cookie=authenticated', 'cookie=empty'), 'inherited', true))
})

test('reject missing, stale or contradictory results without logging the raw receipt', () => {
    for (const result of [
        fresh.replace('cookie=', 'obsolete='),
        fresh.replace('cookie=empty', 'cookie=private-response'),
        fresh.replace('location=false', 'location=true'),
        fresh + '\nINSTRUMENTATION_RESULT: failure=private-response',
        fresh + '\nINSTRUMENTATION_RESULT: cookie=private-response',
        fresh + '\nINSTRUMENTATION_CODE: 0',
        fresh + '\n' + fresh,
    ]) assert.throws(() => verifyLogin(result, 'empty', false), error =>
        error instanceof assert.AssertionError && !error.message.includes('private-response'))
})
