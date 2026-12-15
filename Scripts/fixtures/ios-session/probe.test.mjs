import assert from 'node:assert/strict'
import test from 'node:test'
import { checkLogin } from './probe.mjs'

const id = '00000000-0000-0000-0000-000000000001'
const name = 'TetherTest-Flow-aabbccdd-123'
const row = { name, udid: id, state: 'Booted' }
const list = (...rows) => ({ devices: { ios: rows } })

test('rejects non-test targets before installation', async () => {
    for (const invalid of ['iPhone 17', '', name + '-another']) {
        await assert.rejects(checkLogin(id, invalid, list({ ...row, name: invalid })), assert.AssertionError)
    }
    await assert.rejects(checkLogin('booted', name, list(row)), assert.AssertionError)
})

test('rejects a missing, duplicate, stopped or replaced simulator', async () => {
    for (const listing of [list(), list(row, row), list({ ...row, state: 'Shutdown' }),
        list({ ...row, udid: '00000000-0000-0000-0000-000000000002' })]) {
        await assert.rejects(checkLogin(id, name, listing), assert.AssertionError)
    }
})
