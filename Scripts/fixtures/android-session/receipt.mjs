import assert from 'node:assert/strict'

// Validate a single invocation without echoing instrumentation output.
export function verifyLogin(result, state, granted, clipboard) {
    const lines = result.split(/\r?\n/)
    const requireOne = (prefix, value, label) => {
        const rows = lines.filter(line => line.startsWith(prefix))
        assert.ok(rows.length === 1 && rows[0] === prefix + value, 'Unexpected login probe ' + label)
    }
    requireOne('INSTRUMENTATION_CODE: ', '-1', 'exit status')
    for (const [name, value] of Object.entries({
        session: state,
        cookie: state === 'empty' ? 'empty' : 'authenticated',
        microphone: granted,
        location: granted,
    })) requireOne('INSTRUMENTATION_RESULT: ' + name + '=', value, name)
    const clips = lines.filter(line => /^\s*INSTRUMENTATION_RESULT:\s*clipboard\b/.test(line))
    assert.ok(clipboard === undefined ? clips.length === 0 :
        clips.length === 1 && clips[0] === 'INSTRUMENTATION_RESULT: clipboard=' + clipboard,
        'Unexpected login probe clipboard')
    assert.ok(!lines.some(line => /^INSTRUMENTATION_(FAILED|RESULT: failure=)/.test(line)), 'Login probe failed')
}
