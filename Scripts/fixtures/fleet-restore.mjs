// Operate exclusively on the disposable, loopback-only integration hub.
// No real accounts, host registrations, delivery targets or operator files.
import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { cpSync, renameSync } from 'node:fs'
import { join } from 'node:path'

export async function rehearse({ directory, hub, address, origin, serve, listening, request, read,
    account, control, tokenID, login, upload }) {
    const state = join(directory, 'hub')
    const snapshot = join(directory, 'snapshot')
    async function stop() {
        assert.ok(hub.kill('SIGINT'))
        await hub.done
        assert.equal(hub.exitCode, 0)
    }
    async function restart() {
        hub = serve(address)
        assert.equal(await listening(hub), address)
        await login()
    }
    const id = await tokenID('Control')
    const access = async status => {
        const response = await request('credential replay', origin + '/api/v1/devices', {
            headers: { authorization: 'Bearer ' + control.token }, redirect: 'error',
        })
        await response.body?.cancel()
        assert.equal(response.status, status)
    }
    const build = await upload()
    const bytes = async () => Buffer.from(await (await read('builds/' + build + '/file')).arrayBuffer())
    const expected = await bytes()
    assert.ok(expected.length > 0)
    await access(200)
    await stop()
    cpSync(state, snapshot, { recursive: true, errorOnExist: true, force: false })

    await restart()
    await account({ action: 'revoke', id })
    await access(403)
    await stop()

    // Simulate a newer schema only on a disposable copy. Keep the actual
    // post-backup state for reconciling revocations before reopening access.
    renameSync(state, join(directory, 'post-backup'))
    cpSync(snapshot, state, { recursive: true })
    execFileSync('sqlite3', ['-init', '/dev/null', join(state, 'hub.sqlite3'), 'PRAGMA user_version=9999'],
        { timeout: 5000, stdio: 'pipe', env: { HOME: directory, PATH: process.env.PATH } })
    hub = serve(address)
    await hub.done
    assert.notEqual(hub.exitCode, 0)
    assert.ok(hub.errors.includes('newer version'))
    assert.ok(!hub.errors.includes('the hub listens on'))

    renameSync(state, join(directory, 'incompatible'))
    cpSync(snapshot, state, { recursive: true })
    await restart()
    assert.ok(expected.equals(await bytes()))
    await access(200)
    await account({ action: 'revoke', id })
    await access(403)
    await stop()
    await restart()
    await access(403)
    assert.ok(expected.equals(await bytes()))
    await stop()
}
