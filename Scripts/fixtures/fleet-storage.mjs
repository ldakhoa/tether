// Bound disk pressure to a temporary APFS image. No worker on this
// volume boots. A failed retirement leaves the image for inspection.
import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { existsSync, mkdirSync, mkdtempSync, rmSync, rmdirSync, statfsSync, statSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

function freeMiB(path) {
    const { bavail, bsize } = statfsSync(path)
    return Math.floor(bavail * bsize / 1048576)
}

async function withVolume(size, check) {
    assert.equal(process.platform, 'darwin')
    const minimum = size === '128m' ? 512 : 8192
    assert.ok(freeMiB(tmpdir()) >= minimum, 'insufficient free space for temporary APFS volume')
    const root = mkdtempSync(join(tmpdir(), 'fleet-capacity-'))
    const mount = join(root, 'volume')
    const state = join(mount, 'worker')
    const image = join(root, 'test.sparseimage')
    const run = (tool, ...args) => execFileSync(tool, args, { timeout: 30000, stdio: 'pipe' })
    mkdirSync(mount)
    run('/usr/bin/hdiutil', 'create', '-size', size, '-type', 'SPARSE', '-fs', 'APFS', '-volname', 'FleetTest', image)
    run('/usr/bin/hdiutil', 'attach', '-nobrowse', '-mountpoint', mount, image)
    let clean = false
    try {
        const dev = statSync(mount).dev
        assert.notEqual(dev, statSync(root).dev)
        await check(state, dev, mount, run)
        assert.ok(!existsSync(join(state, 'FleetAVDs')))
        clean = true
    } finally {
        if (!clean) console.error('Inspect the worker image at', image)
        run('/usr/sbin/diskutil', 'eject', mount)
        if (clean) {
            rmSync(image)
            if (existsSync(mount)) rmdirSync(mount)
            rmdirSync(root)
        }
    }
}

export async function withWorkerVolume(check) {
    await withVolume('4480m', async (state, dev, mount, run) => {
        await check(state, async refuse => {
            assert.equal(statSync(state).dev, dev)
            const before = freeMiB(state)
            assert.ok(before >= 4096 && before <= 4480)
            const file = join(mount, 'pressure')
            try {
                run('/usr/sbin/mkfile', '512m', file)
                const low = freeMiB(state)
                assert.ok(low < 4096)
                await refuse()
                return { before, low }
            } finally {
                rmSync(file, { force: true })
            }
        })
    })
}

// The full disk is a private 128 MiB image. Keep CLI, hub, logs and sockets
// outside it so a failure must come from the demo daemon's state filesystem.
export async function withJournalVolume(check) {
    await withVolume('128m', async (state, dev, mount) => {
        mkdirSync(state, { mode: 0o700 })
        await check(state, async refuse => {
            const pressure = join(mount, 'pressure')
            assert.equal(statSync(join(state, 'FleetShutdown')).dev, dev)
            assert.ok(freeMiB(mount) <= 128)
            mkdirSync(pressure)
            try {
                const block = Buffer.alloc(1024 * 1024, 1)
                assert.throws(() => {
                    for (let i = 0; i < 128; i++) writeFileSync(join(pressure, String(i)), block, { flag: 'wx' })
                }, { code: 'ENOSPC' })
                // A failed large write can still leave enough space for markers.
                assert.throws(() => {
                    for (let i = 0; i < 4096; i++) mkdirSync(join(pressure, 'entry-' + i))
                }, { code: 'ENOSPC' })
                await refuse()
            } finally {
                rmSync(pressure, { recursive: true, force: true })
            }
        })
    })
}
