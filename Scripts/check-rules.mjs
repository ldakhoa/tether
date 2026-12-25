#!/usr/bin/env node
// Checks the rules of CLAUDE.md that no other tool enforces:
//
// 1. Nothing private in the tracked text files: home folders, email addresses, device identifiers,
//    team IDs and tailnet host names have to be made-up ones.
// 2. No commit message credits an AI tool.
// 3. A test that waits for real time gets a warning, because a busy Mac makes such tests fail.
//    Only added lines are read, and a warning never fails the check. A comment on the line or the
//    line above, `real-time: <why it is needed>`, says that the wait is meant.
//
//   node Scripts/check-rules.mjs                      # rule 1, in the whole tree
//   node Scripts/check-rules.mjs --base origin/main   # also 2 and 3, for what HEAD adds to main
//
// Exits 1 when rule 1 or 2 is broken. It has no dependencies. What it finds is a slip, not every
// way of writing the same thing. A person's name looks like any other word, and a UUID that names a
// simulator or a device looks like the many that name something else, so neither is checked.
import { execFileSync } from 'node:child_process'
import { lstatSync, readFileSync } from 'node:fs'
import path from 'node:path'
import { fileURLToPath } from 'node:url'

// The made-up people whose home folders tests and guides use, and the folders and accounts that
// every machine of a kind has. Prefer `someone` for a new test.
const HOMES = new Set([
    'someone', 'a', 'al', 'another', 'email', 'me', 'other', 'pat', 'patrick', 'pexample', 'some',
    'test', 'tester', 'tester-home', 'x',
    'Public', 'Shared', 'ci',
])

// Names that nobody can register (RFC 2606 and 6762, and .internal), and made-up ones in use.
const RESERVED_NAME = /(^|\.)(example\.(com|net|org|co\.uk)|example|test|invalid|localhost|local|internal)$/i
const MADE_UP_DOMAINS = new Set(['b.org', 'y.org', 'fake.trycloudflare.com'])
// A picture such as `icon@2x.png` or an Apple identifier has the shape of an address and is none.
const NOT_A_DOMAIN = /^com\.apple(\.|$)|\.(apk|avif|dat|gif|heic|ipa|jpe?g|js|json|mjs|mov|mp4|pdf|png|svg|ts|tsx|webp|zip)$/i

// `/home` inside another path, such as `/test/home/Library`, is an ordinary folder. A flag or an escape
// may stand right before a real one: `-I/Users/…`, `\n/home/…`.
const HOME = /(?:\/Users|(?<![/~$}.][\w.-]*)\/home)\/([A-Za-z0-9][\w.-]*)/g
const WINDOWS_HOME = /\b[A-Za-z]:\\{1,2}Users\\{1,2}([A-Za-z0-9][\w.-]*)/g
const EMAIL = /[A-Za-z0-9._%+-]+@([A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)*\.[A-Za-z]{2,})\b/g
const DEVICE = /\b0000[0-9A-F]{4}-([0-9A-F]{16})\b/gi
const TEAM = /(?<![A-Za-z0-9])(?:DEVELOPMENT_TEAM|TEAM_?ID|teamID|teamIdentifier)["']?\s*[:=]+\s*["']?([A-Z0-9]{10})\b/g
const TAILNET = /\b([\w-]+)\.ts\.net\b/gi

// Made-up serials and teams in use. A new test takes the ones that the messages below suggest.
const SERIALS = /^(?:0{8}.*|0011223344556677|001A2B3C4D5E601E|000C1D2E3F40802E|000A1B2C3D4E001E|000A0B0C0D0E0F0\d)$/i
const TEAMS = /^(?:TEAMID0000|ABCDE12345|([A-Z])\1{4}(\d)\2{4})$/
const TAILNETS = /^(?:example(?:-tailnet)?|mac)$/i

/** What is private in one line of text, as sentences. */
export function privateData(line) {
    const found = []
    for (const pattern of [HOME, WINDOWS_HOME]) {
        for (const [text, name] of line.matchAll(pattern)) {
            if (!HOMES.has(name.replace(/\.+$/, ''))) found.push(`${text} names a home folder; use /Users/someone`)
        }
    }
    for (const [text, domain] of line.matchAll(EMAIL)) {
        if (RESERVED_NAME.test(domain) || MADE_UP_DOMAINS.has(domain) || NOT_A_DOMAIN.test(domain)) continue
        found.push(`${text} can be a real address; use someone@example.com`)
    }
    for (const [text, serial] of line.matchAll(DEVICE)) {
        if (!SERIALS.test(serial)) found.push(`${text} can be a real device; use 00008000-0000000000000001`)
    }
    for (const [, team] of line.matchAll(TEAM)) {
        // Ten capitals without a digit are a word, such as the name of a setting.
        if (/\d/.test(team) && !TEAMS.test(team)) found.push(`${team} can be a real team ID; use TEAMID0000`)
    }
    for (const [text, name] of line.matchAll(TAILNET)) {
        if (!TAILNETS.test(name)) found.push(`${text} names a private network; use mac.example.ts.net`)
    }
    return found
}

const TOOL = '(?:Claude|Codex|ChatGPT|(?:GitHub )?Copilot|Cursor|Gemini|Devin)'
const CREDITS = [
    new RegExp(`^co-authored-by:\\s*${TOOL}(?: (?:Code|Agent|CLI|AI|Opus|Sonnet|Haiku|Fable)\\b[^<]*)?\\s*<`, 'im'),
    /^co-authored-by:.*@(?:[\w-]+\.)*(?:anthropic|openai|cursor)\.com>/im,
    /^claude-session:/im,
    new RegExp(`(?<![a-z])generated (?:with|by) \\[?${TOOL}\\b`, 'i'),
    /\bclaude\.ai\/code\/session_/i,
]

/** The line of a commit message that credits an AI tool, or undefined. */
export function aiCredit(message) {
    return message.split('\n').find(line => CREDITS.some(pattern => pattern.test(line)))
}

const WAITS = [
    {
        file: /\/Tests\/.*\.swift$/,
        line: /\b(?:Task|Thread)\.sleep\b|\busleep\(|\.asyncAfter\(|<=?\s*\.(?:milli)?seconds\(|\btimeout:\s*(?:\.milliseconds\(|(?:\.seconds\()?[0-4](?:\.\d+)?\s*[,)])/,
    },
    {
        file: /\/tests\/.*\.rs$|\/(?:\w+_)?tests\.rs$/,
        line: /\bsleep\(|\belapsed\(\)\s*<=?/,
        // Tokio's paused clock does not wait for the machine.
        unless: /\bstart_paused\b|\btime::pause\(/,
    },
    { file: /\.test\.(?:[cm]?[jt]s|tsx)$/, line: /\bsetTimeout\(|\.waitForTimeout\(/ },
]
const MEANT = /\breal-time:\s*\S/

/** The numbers of the added lines of a test that wait for real time. `text` is the whole file. */
export function realTimeWaits(file, text, added) {
    const rule = WAITS.find(rule => rule.file.test(file))
    if (!rule || rule.unless?.test(text)) return []
    const lines = text.split('\n')
    return added.filter(number => {
        const line = lines[number - 1] ?? ''
        if (/^\s*(?:\/\/|\*)/.test(line) || !rule.line.test(line)) return false
        return !MEANT.test(line) && !MEANT.test(lines[number - 2] ?? '')
    })
}

/** The numbers of the added lines of each file, from `git diff --unified=0`. */
export function addedLines(diff) {
    const files = new Map()
    let numbers = []
    let skip = 0
    for (const line of diff.split('\n')) {
        if (skip > 0) {
            // Inside a hunk, where a line of text can look like a header.
            if (!line.startsWith('\\')) skip -= 1
            continue
        }
        if (line.startsWith('+++ b/')) files.set(line.slice(6).replace(/\t$/, ''), (numbers = []))
        const hunk = /^@@ -\d+(?:,(\d+))? \+(\d+)(?:,(\d+))? @@/.exec(line)
        if (!hunk) continue
        const [removed, start, count] = [Number(hunk[1] ?? 1), Number(hunk[2]), Number(hunk[3] ?? 1)]
        for (let index = 0; index < count; index += 1) numbers.push(start + index)
        skip = removed + count
    }
    return files
}

function main() {
    const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..')
    const git = (...args) =>
        execFileSync('git', ['-c', 'core.quotePath=false', ...args], { cwd: root, encoding: 'utf8', maxBuffer: 1 << 28 })
    const [flag, base, ...rest] = process.argv.slice(2)
    if ((flag !== undefined && (flag !== '--base' || !base)) || rest.length > 0) {
        console.error('usage: node Scripts/check-rules.mjs [--base <revision>]')
        process.exit(2)
    }
    const text = file => {
        const full = path.join(root, file)
        // A file deleted from the working tree is still tracked until that is staged.
        if (!lstatSync(full, { throwIfNoEntry: false })?.isFile()) return ''
        const bytes = readFileSync(full)
        return bytes.includes(0) ? '' : bytes.toString('utf8')
    }

    const problems = []
    const files = git('ls-files', '-z').split('\0').filter(Boolean)
    for (const file of files) {
        text(file).split('\n').forEach((line, index) => {
            for (const problem of privateData(line)) problems.push(`${file}:${index + 1}: ${problem}`)
        })
    }

    let waits = 0
    if (base) {
        for (const entry of git('log', '--no-merges', '-z', '--format=%h%n%B', `${base}..HEAD`, '--').split('\0')) {
            const [commit, ...message] = entry.split('\n')
            const credit = aiCredit(message.join('\n'))
            if (credit) problems.push(`commit ${commit}: "${credit.trim()}" credits an AI tool; take the line out`)
        }
        const diff = git('diff', '--unified=0', '--no-color', '--no-ext-diff', '--src-prefix=a/', '--dst-prefix=b/', `${base}...HEAD`, '--')
        for (const [file, added] of addedLines(diff)) {
            for (const number of realTimeWaits(file, text(file), added)) {
                waits += 1
                const advice = 'This test waits for real time and can fail on a busy Mac. Wait for the event or use a test clock, or say why in a comment: real-time: <reason>'
                console.log(process.env.GITHUB_ACTIONS
                    ? `::warning file=${file},line=${number}::${advice}`
                    : `${file}:${number}: warning: ${advice}`)
            }
        }
    }

    for (const problem of problems) console.error(problem)
    console.log(`Checked ${files.length} files: ${problems.length} to fix, ${waits} warnings.`)
    if (problems.length > 0) process.exit(1)
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) main()
