// Operate exclusively on the disposable, loopback-only integration hub.
// No real accounts, host registrations, delivery targets or operator files.
import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { randomBytes } from 'node:crypto'
import { cpSync, readFileSync, readdirSync, renameSync } from 'node:fs'
import { join } from 'node:path'

export async function rehearse({ directory, hub, address, origin, serve, listening, request, read,
    account, control, tokenID, login, upload, credentials, settings }) {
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
    const invite = await account({ action: 'invite', role: 'qa', email: 'restore@example.com' })
    const reset = await account({ action: 'reset', id: (await settings()).profile.id })
    const secrets = [invite, reset].map(result => result.link.split('#')[1])
    const values = [...credentials, ...secrets]
    assert.ok(values.every(item => typeof item === 'string' && item.length >= 20))
    function checkFiles(folder) {
        // Only this small stopped test fixture. Never follow links or print contents.
        const entries = readdirSync(folder, { withFileTypes: true })
        for (const entry of entries) {
            const path = join(folder, entry.name)
            if (entry.isDirectory()) {
                checkFiles(path)
                continue
            }
            assert.ok(entry.isFile(), 'unexpected entry in backup')
            const data = readFileSync(path)
            assert.ok(values.every(value => !data.includes(value)), 'literal credential in stopped state')
        }
    }
    async function pending() {
        const { invitations, password_resets: resets } = await settings()
        assert.equal(invitations.length, 1)
        assert.equal(resets.length, 1)
        assert.ok(secrets.every(secret => !JSON.stringify([invitations, resets]).includes(secret)))
        return [
            { action: 'revoke_invitation', id: invitations[0].id },
            { action: 'revoke_reset', id: resets[0].id },
        ]
    }
    const revocations = await pending()
    async function confirmRevoked() {
        const state = await settings()
        assert.equal(state.invitations.length, 0)
        assert.equal(state.password_resets.length, 0)
        for (const secret of secrets) {
            const response = await request('closed link', origin + '/api/account', {
                method: 'POST', redirect: 'error', headers: { origin, 'content-type': 'application/json' },
                body: JSON.stringify({ action: 'accept', secret, name: 'Test', password: randomBytes(24).toString('hex') }),
            })
            await response.body?.cancel()
            assert.equal(response.status, 403)
            assert.ok(!response.headers.has('set-cookie'))
        }
    }
    async function reconcile() {
        assert.deepEqual(await pending(), revocations)
        for (const action of revocations) await account(action)
        await confirmRevoked()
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
    checkFiles(snapshot)

    await restart()
    await reconcile()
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
    await reconcile()
    await account({ action: 'revoke', id })
    await access(403)
    await stop()
    await restart()
    await access(403)
    await confirmRevoked()
    assert.ok(expected.equals(await bytes()))
    await stop()
    checkFiles(state)
}
