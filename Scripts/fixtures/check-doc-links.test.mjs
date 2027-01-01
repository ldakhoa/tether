import assert from 'node:assert/strict'
import test from 'node:test'
import { anchorsOf, checkLinks, isGuide, linksOf, missingFromIndex, slug } from '../check-doc-links.mjs'

function check(files, guides = Object.keys(files).filter(isGuide)) {
    return checkLinks({ tracked: Object.keys(files), files: guides, read: file => files[file] })
        .map(({ file, line, target }) => `${file}:${line} ${target}`)
}

test('slugs follow GitHub: lower case, punctuation dropped, spaces to hyphens', () => {
    assert.equal(slug("Watching the Macs' load"), 'watching-the-macs-load')
    assert.equal(slug('Run `tether hub` & **go**'), 'run-tether-hub--go')
    assert.equal(slug('See [the guide](x.md) now'), 'see-the-guide-now')
    assert.equal(slug('Über-Größe 2'), 'über-größe-2')
})

test('repeated headings get -1, -2 and explicit anchors count', () => {
    const anchors = anchorsOf('# A\n## Status\n## Status\n### Status\n<a id="custom"></a>\n<a name=old></a>\n<a name="named">')
    for (const a of ['a', 'status', 'status-1', 'status-2', 'custom', 'named']) assert.ok(anchors.has(a), a)
    assert.ok(!anchors.has('status-3'))
})

test('headings and links inside fenced code blocks are ignored', () => {
    const source = '# Real\n```sh\n# Fake\n[x](missing.md)\n```\n~~~\n[y](missing.md)\n~~~\n[z](a.md)'
    assert.ok(!anchorsOf(source).has('fake'))
    assert.deepEqual(linksOf(source).map(l => l.target), ['a.md'])
})

test('inline code is not scanned for links', () => {
    assert.deepEqual(linksOf('Use `[a](b.md)` or [c](d.md "title") and ![i](<e f.png>)').map(l => l.target), ['d.md', 'e f.png'])
})

test('a link to a missing file, directory-less path or anchor is reported with its line', () => {
    const files = {
        'docs/a.md': '# A\n\n[ok](b.md#target) [gone](c.md)\n[bad](b.md#nope)\n[self](#a) [badself](#zzz)',
        'docs/b.md': '# B\n\n## Target\n',
    }
    assert.deepEqual(check(files), ['docs/a.md:3 c.md', 'docs/a.md:4 b.md#nope', 'docs/a.md:5 #zzz'])
})

test('relative paths resolve from the file, directories and non-Markdown files need no anchor', () => {
    const files = {
        'README.md': '[d](docs/) [t](Tools/x/run.sh#L10) [up](docs/../Core/README.md)',
        'docs/a.md': '[r](../README.md) [p](../Tools/x/run.sh) [m](mailto:a@b.c) [h](https://x.y/z#q) [abs](/etc)',
        'Core/README.md': '# Core',
        'Tools/x/run.sh': '',
    }
    assert.deepEqual(check(files), [])
})

test('only guides and READMEs are checked', () => {
    assert.ok(isGuide('README.ja.md') && isGuide('docs/fleet.md') && isGuide('Tools/fleet-docs/README.md'))
    assert.ok(isGuide('Packages/TetherRemote/Web/README.md') && isGuide('Core/README.md'))
    assert.ok(!isGuide('Core/crates/x/README.md') && !isGuide('docs/sub/a.md') && !isGuide('CLAUDE.md'))
})

test('a guide the index does not link is reported, and a link to one of its sections counts', () => {
    const files = {
        'docs/README.md': '# Guides\n[a](a.md) [b](b.md#part) [core](../Core/README.md)\n```\n[c](c.md)\n```',
        'docs/a.md': '[c](c.md)',
        'docs/b.md': '## Part',
        'docs/c.md': '',
        'docs/examples/d.md': '',
        'Core/README.md': '',
    }
    assert.deepEqual(missingFromIndex({ tracked: Object.keys(files), read: file => files[file] }), ['docs/c.md'])
})
