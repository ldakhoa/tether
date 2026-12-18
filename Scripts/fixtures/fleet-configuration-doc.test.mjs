import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { readFileSync } from 'node:fs'
import path from 'node:path'
import test from 'node:test'
import { fileURLToPath } from 'node:url'

// docs/fleet-configuration.md lists every setting an operator can change. This check keeps it
// complete: every `TETHER_HUB_*` and `TETHER_FLEET_*` environment variable that the Rust or Swift
// source reads (or sets for a child process) must be named on that page.

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..')
const PAGE = 'docs/fleet-configuration.md'
const NAME = /\bTETHER_(?:HUB|FLEET)_[A-Z0-9_]+\b/g
const SOURCE = [/^Core\/crates\/[^/]+\/src\/.+\.rs$/, /^Packages\/[^/]+\/Sources\/.+\.swift$/]

// Names the page leaves out on purpose, each with the reason. Empty: nothing is left out.
const ALLOWED = new Map([
    // ['TETHER_HUB_EXAMPLE', 'why an operator never sets it'],
])

/** The tracked Rust and Swift files of the products, without files that only hold tests. */
export function sourceFiles(tracked) {
    return tracked.filter(file =>
        SOURCE.some(pattern => pattern.test(file)) &&
        !/(?:^|\/)(?:tests?|Tests)\//.test(file) &&
        !/(?:^|\/)(?:tests|[^/]*_tests|[^/]*Tests)\.(?:rs|swift)$/.test(file))
}

/** The variable names a file's non-test code mentions; names containing `_TEST_` are test hooks. */
export function variablesOf(source) {
    // A `#[cfg(test)] mod …` ends a Rust file by convention: what follows is test code.
    const cut = source.search(/^#\[cfg\(test\)\]\s*\n\s*(?:pub(?:\([a-z]+\))?\s+)?mod\s/m)
    const code = cut === -1 ? source : source.slice(0, cut)
    return [...code.matchAll(NAME)].map(match => match[0]).filter(name => !name.includes('_TEST_'))
}

/** The names that `page` does not mention and that are not allowed to be missing. */
export function missing(names, page, allowed = ALLOWED) {
    return [...names].filter(name => !allowed.has(name) && !page.includes(name)).sort()
}

test('variables are found in code and test hooks and test modules are ignored', () => {
    const source = 'let a = "TETHER_HUB_STATE_DIR";\nlet b = "TETHER_HUB_TEST_LOG";\n#[cfg(test)]\nmod tests {\n    "TETHER_FLEET_ONLY_IN_TESTS"\n}\n'
    assert.deepEqual(variablesOf(source), ['TETHER_HUB_STATE_DIR'])
    assert.deepEqual(variablesOf('x TETHER_FLEET_SESSION y TETHER_HUB_API_TOKEN_2'), ['TETHER_FLEET_SESSION', 'TETHER_HUB_API_TOKEN_2'])
    assert.deepEqual(sourceFiles([
        'Core/crates/tether-hub/src/command.rs',
        'Core/crates/tether-hub/src/fleet/circuit_tests.rs',
        'Core/crates/tether-hub/tests/http.rs',
        'Packages/TetherDaemon/Sources/TetherDaemonCore/DaemonOptions.swift',
        'Packages/TetherDaemon/Tests/TetherDaemonTests/DaemonOptionsTests.swift',
        'docs/fleet-hub.md',
    ]), [
        'Core/crates/tether-hub/src/command.rs',
        'Packages/TetherDaemon/Sources/TetherDaemonCore/DaemonOptions.swift',
    ])
})

test('the page is checked against names that are missing from it', () => {
    assert.deepEqual(missing(['TETHER_HUB_A', 'TETHER_HUB_B', 'TETHER_FLEET_C'], 'Sets `TETHER_HUB_B`.'), ['TETHER_FLEET_C', 'TETHER_HUB_A'])
    assert.deepEqual(missing(['TETHER_HUB_A'], '', new Map([['TETHER_HUB_A', 'a reason']])), [])
})

test('every TETHER_HUB_ and TETHER_FLEET_ variable the source reads is on the configuration page', () => {
    const tracked = execFileSync('git', ['ls-files', '-z'], { cwd: root, encoding: 'utf8', maxBuffer: 1 << 28 })
        .split('\0')
        .filter(Boolean)
    const names = new Set()
    for (const file of sourceFiles(tracked)) {
        for (const name of variablesOf(readFileSync(path.join(root, file), 'utf8'))) names.add(name)
    }
    assert.ok(names.has('TETHER_HUB_STATE_DIR'), 'the scan found no hub variables: is it looking in the right folders?')
    const page = readFileSync(path.join(root, PAGE), 'utf8')
    const absent = missing(names, page)
    assert.deepEqual(absent, [], `${PAGE} does not mention ${absent.join(', ')}`)
    for (const [name] of ALLOWED) assert.ok(names.has(name), `${name} is allowed but no source uses it: remove it from the list`)
})
