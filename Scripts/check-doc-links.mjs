#!/usr/bin/env node
// Checks that every relative link in the tracked guides and READMEs resolves to a tracked file,
// and that every `#anchor` into a Markdown file matches a heading (GitHub's slug rules) or an
// explicit `<a id>` / `<a name>` there, and that `docs/README.md` links every guide in `docs/`.
// Prints `file:line: broken link <target>` or the missing guide for each failure and exits 1.
// Run from anywhere: `node Scripts/check-doc-links.mjs`. No dependencies.
import { execFileSync } from 'node:child_process'
import { readFileSync } from 'node:fs'
import path from 'node:path'
import { fileURLToPath } from 'node:url'

const GUIDES = [
    /^README[^/]*\.md$/,
    /^docs\/[^/]+\.md$/,
    /^Core\/README\.md$/,
    /^Fleet\/README\.md$/,
    /^Linux\/README\.md$/,
    /^Tools\/[^/]+\/README\.md$/,
    /^Packages\/[^/]+\/README\.md$/,
    /^Packages\/[^/]+\/[^/]+\/README\.md$/,
]

export function isGuide(file) {
    return GUIDES.some(pattern => pattern.test(file))
}

// The text of a line as GitHub renders it, enough for slugs: no links, code marks or emphasis.
function plain(text) {
    return text
        .replace(/!?\[([^\]]*)\]\([^)]*\)/g, '$1')
        .replace(/<[^>]+>/g, '')
        .replace(/[`*]/g, '')
        .trim()
}

export function slug(text) {
    return plain(text)
        .toLowerCase()
        .replace(/[^\p{L}\p{N}\p{M}\s_-]/gu, '')
        .replace(/\s/g, '-')
}

// Lines with fenced code blocks blanked out, so links and headings inside them are ignored.
function withoutFences(source) {
    let fence = null
    return source.split('\n').map(line => {
        const m = line.match(/^ {0,3}(`{3,}|~{3,})/)
        if (fence) {
            if (m && m[1][0] === fence[0] && m[1].length >= fence.length && line.trim() === m[1]) fence = null
            return ''
        }
        if (m) {
            fence = m[1]
            return ''
        }
        return line
    })
}

export function anchorsOf(source) {
    const anchors = new Set()
    const seen = new Map()
    for (const line of withoutFences(source)) {
        const heading = line.match(/^ {0,3}#{1,6}[ \t]+(.*?)(?:[ \t]+#+)?[ \t]*$/)
        if (heading) {
            const base = slug(heading[1])
            const count = seen.get(base) ?? 0
            seen.set(base, count + 1)
            anchors.add(count === 0 ? base : `${base}-${count}`)
        }
        for (const m of line.matchAll(/<a\s[^>]*\b(?:id|name)\s*=\s*["']([^"']+)["']/gi)) anchors.add(m[1])
    }
    return anchors
}

const SCHEME = /^(?:[a-z][a-z0-9+.-]*:|\/\/|\/)/i

export function linksOf(source) {
    const links = []
    withoutFences(source).forEach((line, index) => {
        const text = line.replace(/`+[^`]*`+/g, match => ' '.repeat(match.length))
        for (const m of text.matchAll(/\]\(\s*(<[^>]*>|[^)\s]*)(?:\s+(?:"[^"]*"|'[^']*'))?\s*\)/g)) {
            links.push({ line: index + 1, target: m[1].replace(/^<|>$/g, '') })
        }
        const definition = text.match(/^ {0,3}\[[^\]]+\]:\s*(<[^>]*>|\S+)/)
        if (definition) links.push({ line: index + 1, target: definition[1].replace(/^<|>$/g, '') })
    })
    return links
}

// `read(file)` returns a tracked file's text; `tracked` lists every tracked path.
export function checkLinks({ tracked, files, read }) {
    const trackedSet = new Set(tracked)
    const directories = new Set()
    for (const file of tracked) {
        for (let dir = path.posix.dirname(file); dir !== '.' && !directories.has(dir); dir = path.posix.dirname(dir)) {
            directories.add(dir)
        }
    }
    const anchorCache = new Map()
    const anchorsIn = file => {
        if (!anchorCache.has(file)) anchorCache.set(file, anchorsOf(read(file)))
        return anchorCache.get(file)
    }
    const failures = []
    for (const file of files) {
        for (const { line, target } of linksOf(read(file))) {
            if (target === '' || SCHEME.test(target)) continue
            const [location, fragment] = target.split('#', 2)
            const [pathPart] = location.split('?')
            let resolved = file
            if (pathPart !== '') {
                try {
                    resolved = path.posix.normalize(path.posix.join(path.posix.dirname(file), decodeURIComponent(pathPart)))
                } catch {
                    failures.push({ file, line, target })
                    continue
                }
                resolved = resolved.replace(/\/$/, '')
                if (!trackedSet.has(resolved) && !directories.has(resolved)) {
                    failures.push({ file, line, target })
                    continue
                }
            }
            if (fragment === undefined || fragment === '' || !trackedSet.has(resolved) || !resolved.endsWith('.md')) continue
            if (/^L\d+(?:C\d+)?(?:-L\d+(?:C\d+)?)?$/.test(fragment)) continue
            let wanted = fragment
            try {
                wanted = decodeURIComponent(fragment)
            } catch {}
            if (!anchorsIn(resolved).has(wanted)) failures.push({ file, line, target })
        }
    }
    return failures
}

// The guides in `docs/` that the index, `docs/README.md`, does not link.
export function missingFromIndex({ tracked, read }) {
    const index = 'docs/README.md'
    const linked = new Set(linksOf(read(index)).map(({ target }) => path.posix.join('docs', target.split('#')[0])))
    return tracked.filter(file => /^docs\/[^/]+\.md$/.test(file) && file !== index && !linked.has(file))
}

function main() {
    const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..')
    const tracked = execFileSync('git', ['ls-files', '-z'], { cwd: root, encoding: 'utf8', maxBuffer: 1 << 28 })
        .split('\0')
        .filter(Boolean)
    const files = tracked.filter(isGuide)
    const read = file => readFileSync(path.join(root, file), 'utf8')
    const failures = checkLinks({ tracked, files, read })
    const missing = missingFromIndex({ tracked, read })
    for (const { file, line, target } of failures) console.log(`${file}:${line}: broken link ${target}`)
    if (failures.length > 0) {
        console.error(`${failures.length} broken link${failures.length === 1 ? '' : 's'} in ${files.length} files`)
    }
    for (const file of missing) console.error(`${file}: add a line for this guide to docs/README.md`)
    if (failures.length > 0 || missing.length > 0) process.exit(1)
    console.log(`Checked the links in ${files.length} files.`)
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) main()
