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

test('require the expected clipboard receipt on that invocation only', () => {
    const clean = fresh + '\nINSTRUMENTATION_RESULT: clipboard=checked-empty'
    const retained = fresh.replace('session=empty', 'session=inherited')
        .replace('cookie=empty', 'cookie=authenticated').replaceAll('false', 'true')
    const seeded = retained + '\nINSTRUMENTATION_RESULT: clipboard=round-trip'
    verifyLogin(clean, 'empty', false, 'checked-empty')
    verifyLogin(seeded, 'inherited', true, 'round-trip')
    for (const result of [
        fresh,
        clean.replace('clipboard=checked-empty', 'clipboard=unavailable'),
        clean.replace('clipboard=checked-empty', 'clipboard=unexpected'),
        clean.replace('clipboard=checked-empty', 'clipboard=round-trip'),
        clean + '\nINSTRUMENTATION_RESULT: clipboard=checked-empty',
        clean + '\nINSTRUMENTATION_RESULT: clipboard = unexpected',
        clean + '\nINSTRUMENTATION_RESULT: clipboard=synthetic-unexpected-content',
    ]) assert.throws(() => verifyLogin(result, 'empty', false, 'checked-empty'), {
        message: 'Unexpected login probe clipboard',
    })
    assert.throws(() => verifyLogin(seeded, 'inherited', true), /Unexpected login probe clipboard/)
    assert.throws(() => verifyLogin(seeded.replace('round-trip', 'mismatch'), 'inherited', true, 'round-trip'),
        /Unexpected login probe clipboard/)
})
