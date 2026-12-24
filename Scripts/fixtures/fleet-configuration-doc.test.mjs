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

// Names the page leaves out on purpose, each with the reason an operator never sets it.
const ALLOWED = new Map([
    ['TETHER_FLEET_WORKER_PAST', 'the worker supervisor sets it for a process it starts'],
    ['TETHER_FLEET_WORKER_MACHINE', 'the worker supervisor sets it for a process it starts'],
    ['TETHER_FLEET_WORKER_SAVE', 'the worker supervisor sets it for a process it starts'],
])

/** The tracked Rust and Swift files of the products, without files that only hold tests. */
export function sourceFiles(tracked) {
    return tracked.filter(file =>
        SOURCE.some(pattern => pattern.test(file)) &&
        !/(?:^|\/)(?:tests?|Tests)\//.test(file) &&
        !/(?:^|\/)(?:tests|[^/]*_tests|[^/]*Tests)\.(?:rs|swift)$/.test(file))
}

const TEST_MODULE = /^[ \t]*#\[cfg\(test\)\]\s*\n\s*(?:pub(?:\([a-z]+\))?\s+)?mod\s+\w+\s*([;{])/gm

/** The index just after the `}` that closes the block opened at `open`, or the end of the text. */
function closing(source, open) {
    let depth = 0
    for (let at = open; at < source.length; at++) {
        const char = source[at]
        if (char === '"') {
            // A string: braces inside it do not count.
            for (at++; at < source.length && source[at] !== '"'; at++) if (source[at] === '\\') at++
        } else if (char === '/' && source[at + 1] === '/') {
            at = source.indexOf('\n', at)
            if (at === -1) return source.length
        } else if (char === '{') {
            depth++
        } else if (char === '}' && --depth === 0) {
            return at + 1
        }
    }
    return source.length
}

/**
 * The source without its test modules. `#[cfg(test)] mod name;` names a file of tests, which
 * `sourceFiles` leaves out, and can stand anywhere among the production code; `#[cfg(test)] mod
 * name { … }` holds tests inline. Only the module itself is removed, so what follows it is kept.
 */
export function withoutTests(source) {
    let code = ''
    let from = 0
    for (const match of source.matchAll(TEST_MODULE)) {
        if (match.index < from) continue
        code += source.slice(from, match.index)
        from = match[1] === ';' ? match.index + match[0].length : closing(source, match.index + match[0].length - 1)
    }
    return code + source.slice(from)
}

/** The variable names a file's non-test code mentions; names containing `_TEST_` are test hooks. */
export function variablesOf(source) {
    return [...withoutTests(source).matchAll(NAME)].map(match => match[0]).filter(name => !name.includes('_TEST_'))
}

/** Whether `page` names `name` as a whole word: `TETHER_HUB_API` is not named by `TETHER_HUB_API_TOKEN`. */
function mentions(page, name) {
    return new RegExp(`(?<![A-Za-z0-9_])${name}(?![A-Za-z0-9_])`).test(page)
}

/** The names that `page` does not mention and that are not allowed to be missing. */
export function missing(names, page, allowed = ALLOWED) {
    return [...names].filter(name => !allowed.has(name) && !mentions(page, name)).sort()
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

test('a test module declared among the production code hides only itself', () => {
    const source = [
        'let a = "TETHER_HUB_BEFORE";',
        '#[cfg(test)]',
        'mod circuit_tests;',
        'let b = "TETHER_HUB_AFTER_DECLARATION";',
        '#[cfg(test)]',
        'pub(crate) mod helpers {',
        '    let s = "}{ TETHER_FLEET_IN_INLINE_TESTS";',
        '    fn nested() { let c = "TETHER_FLEET_NESTED_TESTS"; }',
        '}',
        'let d = "TETHER_FLEET_AFTER_INLINE";',
        '#[cfg(test)]',
        'mod tests {',
        '    let e = "TETHER_HUB_LAST_TESTS";',
        '}',
        '',
    ].join('\n')
    assert.deepEqual(variablesOf(source), ['TETHER_HUB_BEFORE', 'TETHER_HUB_AFTER_DECLARATION', 'TETHER_FLEET_AFTER_INLINE'])
})

test('a name is found on the page only as a whole word', () => {
    assert.deepEqual(missing(['TETHER_HUB_API'], 'Sets `TETHER_HUB_API_TOKEN`.'), ['TETHER_HUB_API'])
    assert.deepEqual(missing(['TETHER_HUB_API_TOKEN'], 'Sets `TETHER_HUB_API`.'), ['TETHER_HUB_API_TOKEN'])
    assert.deepEqual(missing(['TETHER_HUB_API'], 'Sets `TETHER_HUB_API`, and TETHER_HUB_API_TOKEN.'), [])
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
    assert.ok(names.has('TETHER_HUB_REQUIRE_DEVICE_POOLS'), 'the scan missed a variable that is read after a test module declaration')
    const page = readFileSync(path.join(root, PAGE), 'utf8')
    const absent = missing(names, page)
    assert.deepEqual(absent, [], `${PAGE} does not mention ${absent.join(', ')}`)
    for (const [name] of ALLOWED) assert.ok(names.has(name), `${name} is allowed but no source uses it: remove it from the list`)
})
