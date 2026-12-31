import assert from 'node:assert/strict'
import test from 'node:test'
import { runInNewContext } from 'node:vm'
import { checkMissingDevice } from './fleet-browser.mjs'

async function until(description, ready) {
    for (let i = 0; i < 4; i++) if (await ready()) return
    throw new Error(description)
}

function page({ title = 'Device Unavailable', phone = 'Fake iPhone', opens = true } = {}) {
    let arrived = false
    let clicked = 0
    let expanded = false
    const document = {
        body: { innerText: 'private page' },
        querySelector(selector) {
            if (selector === '#stage-title') return { innerText: arrived ? title : 'Connecting' }
            if (selector === '#sidebar-show') return { getAttribute: () => String(expanded) }
            if (selector === '#sidebar') return { innerText: expanded || !opens ? phone : '' }
            return null
        },
    }
    return {
        run(command) {
            assert.deepEqual(command, ['click', '#sidebar-show'])
            ++clicked
            // Changing from the loading layout to the connected one can hide the picker.
            expanded = arrived && opens
        },
        evaluate(code) {
            const value = runInNewContext(code, { document })
            arrived = true
            document.body.innerText = title
            return value
        },
        clicks: () => clicked,
    }
}

test('wait for the linked device refusal before opening the inventory once', async () => {
    const qa = page()
    await checkMissingDevice(qa, until)
    assert.equal(qa.clicks(), 1)
})

test('a different refusal, a closed list and a missing phone cannot prove the pinned link', async () => {
    for (const fixture of [{ title: 'No Longer Available' }, { opens: false }, { phone: 'private page' }]) {
        const qa = page(fixture)
        await assert.rejects(checkMissingDevice(qa, until), error => {
            assert.doesNotMatch(error.message, /private page/)
            return /Missing device/.test(error.message)
        })
        assert.equal(qa.clicks(), fixture.title ? 0 : 1)
    }
})
