// Bound disk pressure to a temporary APFS image. No worker on this
// volume boots. A failed retirement leaves the image for inspection.
import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { existsSync, mkdirSync, mkdtempSync, rmSync, rmdirSync, statfsSync, statSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

function freeMiB(path) {
    const { bavail, bsize } = statfsSync(path)
    return Math.floor(bavail * bsize / 1048576)
}

export async function withWorkerVolume(check) {
    assert.equal(process.platform, 'darwin')
    assert.ok(freeMiB(tmpdir()) >= 8192, 'need 8 GiB free for the temporary worker test')
    const root = mkdtempSync(join(tmpdir(), 'fleet-capacity-'))
    const mount = join(root, 'volume')
    const state = join(mount, 'worker')
    const image = join(root, 'test.sparseimage')
    const run = (tool, ...args) => execFileSync(tool, args, { timeout: 30000, stdio: 'pipe' })
    mkdirSync(mount)
    run('/usr/bin/hdiutil', 'create', '-size', '4480m', '-type', 'SPARSE', '-fs', 'APFS', '-volname', 'FleetTest', image)
    run('/usr/bin/hdiutil', 'attach', '-nobrowse', '-mountpoint', mount, image)
    let clean = false
    try {
        const dev = statSync(mount).dev
        assert.notEqual(dev, statSync(root).dev)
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
