import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { mkdtempSync, mkdirSync, renameSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import test from 'node:test'
import { fileURLToPath } from 'node:url'

// Exercise the same Foundation code before booting an iOS simulator. Each run
// has a fresh process and the only shared state is this temporary directory.
test('the private HTTP probe needs the exact cached response in each cold process', {
    skip: process.platform !== 'darwin' && 'requires Apple Foundation',
}, t => {
    const dir = mkdtempSync(join(tmpdir(), 'tether-cache-'))
    t.after(() => rmSync(dir, { recursive: true, force: true }))
    const app = join(dir, 'control')
    const root = join(dir, 'cache')
    const here = fileURLToPath(new URL('.', import.meta.url))
    execFileSync('/usr/bin/xcrun', ['--sdk', 'macosx', 'clang', '-fobjc-arc', '-Werror', '-framework', 'Foundation',
        '-I', here, '-x', 'objective-c', '-', '-o', app], {
        timeout: 90_000, input: `
#import "PrivateNetworkProbe.m"
int main(int argc, const char *argv[]) {
    @autoreleasepool {
        if (argc != 3) return 2;
        NSURL *directory = [NSURL fileURLWithPath:[NSString stringWithUTF8String:argv[1]] isDirectory:YES];
        BOOL counted = NO;
        NSString *failure = probe(directory, strcmp(argv[2], "seed") == 0, &counted);
        puts(failure ? failure.UTF8String : "ok");
    }
    return 0;
}
`,
    })
    const run = mode => execFileSync(app, [root, mode], {
        cwd: dir, env: { HOME: dir, TMPDIR: dir }, encoding: 'utf8', timeout: 40_000,
    }).trim()
    assert.equal(run('resume'), 'network-cache-directory')
    assert.equal(run('seed'), 'ok')
    assert.equal(run('seed'), 'network-inherited')
    assert.equal(run('resume'), 'ok')
    assert.equal(run('reinstall'), 'ok')

    // The port file and an empty cache directory must never count as a hit.
    renameSync(join(root, 'Responses'), join(dir, 'saved'))
    mkdirSync(join(root, 'Responses'))
    assert.equal(run('resume'), 'network-cache')
    writeFileSync(join(root, 'port'), '')
    assert.equal(run('reinstall'), 'network-cache-port')
})
