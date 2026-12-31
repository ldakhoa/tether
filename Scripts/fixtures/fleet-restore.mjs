// Operate exclusively on the disposable, loopback-only integration hub.
// No real accounts, host registrations, delivery targets or operator files.
import assert from 'node:assert/strict'
import { createHash, randomBytes } from 'node:crypto'
import { cpSync, mkdirSync, readFileSync, readdirSync, renameSync } from 'node:fs'
import { join, relative } from 'node:path'
import { DatabaseSync } from 'node:sqlite'

// Inspect only the small stopped test instance. Do not open the preserved snapshot in SQLite.
function database(folder, write, inspect) {
    const db = new DatabaseSync(join(folder, 'hub.sqlite3'), { readOnly: !write })
    try {
        return inspect(db)
    } finally {
        db.close()
    }
}

function inventory(folder) {
    return database(folder, false, db => {
        assert.equal(db.prepare('PRAGMA integrity_check').get().integrity_check, 'ok')
        assert.deepEqual(db.prepare('PRAGMA foreign_key_check').all(), [])
        const apps = db.prepare('SELECT count(*) AS count FROM apps').get().count
        const builds = db.prepare('SELECT id, app_id, bytes FROM builds ORDER BY id').all()
        return { apps, builds, version: db.prepare('PRAGMA user_version').get().user_version }
    })
}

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
    // A second browser has its own credentials. It never receives the administrator's cookie.
    const email = 'second@example.com'
    const password = randomBytes(24).toString('hex')
    const invited = await account({ action: 'invite', role: 'qa', email })
    const accepted = invited.link.split('#')[1]
    const values = [...credentials, password, accepted]
    async function second(role, first = false) {
        const body = first ? { action: 'accept', secret: accepted, name: 'Second', password }
            : { action: 'sign_in', email, password }
        const login = await request('second client', origin + '/api/account', {
            method: 'POST', redirect: 'error', headers: { origin, 'content-type': 'application/json' },
            body: JSON.stringify(body),
        })
        await login.body?.cancel()
        assert.ok(login.ok)
        const cookie = login.headers.get('set-cookie')?.split(';')[0]
        assert.ok(cookie)
        values.push(cookie.slice(cookie.indexOf('=') + 1))
        const response = await request('second profile', origin + '/api/account', {
            headers: { cookie }, redirect: 'error',
        })
        assert.equal(response.status, 200)
        const profile = await response.json()
        assert.equal(profile.profile.role, role)
        assert.equal(profile.members, undefined)
        return profile.profile.id
    }
    const member = await second('qa', true)
    async function team() {
        const { workspace, members, tokens } = await settings()
        assert.equal(members.length, 2)
        return { workspace, members, tokens: tokens.map(token => token.id).sort() }
    }
    const original = await team()
    assert.equal(original.tokens.length, 2)
    const invite = await account({ action: 'invite', role: 'qa', email: 'restore@example.com' })
    const reset = await account({ action: 'reset', id: (await settings()).profile.id })
    const secrets = [invite, reset].map(result => result.link.split('#')[1])
    values.push(...secrets)
    assert.ok(values.every(item => typeof item === 'string' && item.length >= 20))
    function checkFiles(folder, root = folder, files = []) {
        // Only this small stopped test fixture. Never follow links or print contents.
        const entries = readdirSync(folder, { withFileTypes: true })
        for (const entry of entries.sort((a, b) => a.name.localeCompare(b.name))) {
            const path = join(folder, entry.name)
            if (entry.isDirectory()) {
                checkFiles(path, root, files)
                continue
            }
            assert.ok(entry.isFile(), 'unexpected entry in backup')
            const data = readFileSync(path)
            assert.ok(values.every(value => !data.includes(value)), 'literal credential in stopped state')
            files.push({ file: relative(root, path), bytes: data.length,
                digest: createHash('sha256').update(data).digest('hex') })
        }
        return files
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
        await account({ action: 'role', id: member, role: 'viewer' })
        assert.equal(await second('viewer'), member)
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
    const saved = inventory(state)
    assert.equal(saved.apps, 1)
    assert.equal(saved.builds.length, 1)
    assert.equal(String(saved.builds[0].id), String(build))
    assert.equal(saved.builds[0].bytes, expected.length)
    const files = checkFiles(state)
    const copy = (from, to) => cpSync(from, to, { recursive: true, errorOnExist: true, force: false })
    const started = performance.now()
    copy(state, snapshot)
    assert.deepEqual(checkFiles(snapshot), files)
    const backupMs = Math.ceil(performance.now() - started)

    await restart()
    await reconcile()
    await account({ action: 'revoke', id })
    await access(403)
    const current = await team()
    assert.equal(current.tokens.length, 1)
    await stop()

    // Isolate the later state. An interrupted copy is not a recovery point, even if its
    // database is readable. Compare every file before starting any listener.
    const later = join(directory, 'post-backup')
    renameSync(state, later)
    const laterFiles = checkFiles(later)
    function restore(from) {
        assert.deepEqual(checkFiles(from), files, 'incomplete snapshot')
        copy(from, state)
        assert.deepEqual(checkFiles(state), files, 'incomplete restore')
    }
    const partial = join(directory, 'partial')
    mkdirSync(partial, { mode: 0o700 })
    copy(join(snapshot, 'hub.sqlite3'), join(partial, 'hub.sqlite3'))
    assert.throws(() => restore(partial), /incomplete snapshot/)

    // A previous binary must refuse a newer schema without downgrading it in place.
    restore(snapshot)
    database(state, true, db => db.exec('PRAGMA user_version=9999'))
    const roster = readFileSync(join(state, 'hub.json'))
    // A different advertised address makes an early roster write visible even on port reuse.
    hub = serve('127.0.0.1:0', { TETHER_HUB_PUBLIC_ORIGIN: 'https://restore.example.test' })
    await hub.done
    assert.notEqual(hub.exitCode, 0)
    assert.ok(hub.errors.includes('newer version'))
    assert.ok(!hub.errors.includes('the hub listens on'))
    assert.equal(inventory(state).version, 9999)
    assert.ok(roster.equals(readFileSync(join(state, 'hub.json'))), 'refused restart rewrote the roster')
    renameSync(state, join(directory, 'incompatible'))

    const recovering = performance.now()
    restore(snapshot)
    assert.deepEqual(inventory(state), saved)
    await restart()
    assert.deepEqual(await team(), original)
    assert.equal(await second('qa'), member)
    assert.ok(expected.equals(await bytes()))
    await access(200)
    await reconcile()
    await account({ action: 'revoke', id })
    await access(403)
    await stop()
    await restart()
    await access(403)
    await confirmRevoked()
    assert.deepEqual(await team(), current)
    assert.equal(await second('viewer'), member)
    assert.ok(expected.equals(await bytes()))
    await stop()
    assert.deepEqual(inventory(state), saved)
    checkFiles(state)
    assert.deepEqual(checkFiles(snapshot), files)
    assert.deepEqual(checkFiles(later), laterFiles)
    const restoreMs = Math.ceil(performance.now() - recovering)
    const total = files.reduce((sum, file) => sum + file.bytes, 0)
    console.log(`Fleet snapshot copied and checked ${files.length} files (${total} bytes) in ${backupMs} ms. ` +
        `Restored, reconciled and rechecked ${saved.apps} app, ${saved.builds.length} build and ` +
        `${current.members.length} members in ${restoreMs} ms.`)
}
