// The publishing scripts of the Linux programs and the hub's image, run against stand-ins for `gh`
// and `docker`: nothing is replaced, an upload that stopped halfway can be run again, and the
// image's moving tags only move forward. The real commands are rehearsed by
// .github/workflows/fleet-linux-programs.yml.
import assert from 'node:assert/strict'
import { createHash } from 'node:crypto'
import { spawnSync } from 'node:child_process'
import { chmodSync, copyFileSync, symlinkSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import test from 'node:test'
import { fileURLToPath } from 'node:url'

const scripts = fileURLToPath(new URL('../../Tools/tether-distribution/', import.meta.url))
const archive = 'tether-1.2.3-linux.tar.gz'

// A release is a folder with a file per asset. FAIL_UPLOAD names an upload that stops halfway.
const gh = `#!/usr/bin/env bash
set -eu
echo "$*" >> "$STAND/calls"
[[ $1 == release && -d $STAND/release ]] || exit 1
case $2 in
  view)
    [[ $3 == v1.2.3 ]] || exit 1
    for file in "$STAND"/release/*; do
      [[ -e $file ]] || continue
      name=\${file##*/}
      state=uploaded
      [[ ! -e $STAND/starter/$name ]] || state=starter
      printf '%s\\t%s\\n' "$name" "$state"
    done ;;
  download) cp "$STAND/release/$5" "$7/" ;;
  upload)
    name=\${4##*/}
    [[ ! -e $STAND/release/$name ]] || { echo already_exists >&2; exit 1; }
    [[ \${FAIL_UPLOAD-} != "$name" ]] || exit 1
    cp "$4" "$STAND/release/" ;;
esac
`

// Signs like Sparkle's tool, with a signature that is the file's size. SIGNED_BY names the key.
const signUpdate = `#!/usr/bin/env bash
set -eu
echo "sign_update $*" >> "$STAND/calls"
[[ \${SIGNED_BY-release} != nobody ]] || exit 1
printf 'sparkle:edSignature="%s+/%s==" length="%s"\\n' "\${SIGNED_BY-release}" "$(wc -c < "\${!#}" | tr -d ' ')" 1
`

// Accepts what the release key signed, as the installed programs do.
const checkSignature = `#!/usr/bin/env bash
set -eu
[[ $(cat "$2") == "release+/$(wc -c < "$1" | tr -d ' ')==" ]]
`

// A registry is a folder with a file per tag, holding the digests the tag stands for.
const docker = `#!/usr/bin/env bash
set -eu
echo "$*" >> "$STAND/calls"
tag_file() { printf '%s/registry/%s' "$STAND" "\${1##*:}"; }
case "$1 $2 \${3-}" in
  'buildx imagetools inspect')
    if [[ $4 == --raw ]]; then
      printf '{"manifests":['
      sep=
      for arch in $(cat "$(tag_file "$5")"); do
        printf '%s{"platform":{"os":"linux","architecture":"%s"}}' "$sep" "$arch"; sep=,
      done
      printf ']}\\n'
    elif [[ -n \${REGISTRY_ERROR-} ]]; then echo "$REGISTRY_ERROR" >&2; exit 1
    elif [[ ! -e $(tag_file "$4") ]]; then echo "ERROR: $4: not found" >&2; exit 1
    fi ;;
  'buildx imagetools create')
    shift 3
    tags=()
    content=
    while (($#)); do
      case $1 in
        -t) tags+=("$2"); shift 2 ;;
        *@sha256:a*) content="$content amd64"; shift ;;
        *@sha256:b*) content="$content arm64"; shift ;;
        *) content=$(cat "$(tag_file "$1")"); shift ;;
      esac
    done
    for tag in "\${tags[@]}"; do echo $content > "$(tag_file "$tag")"; done ;;
  'load -i '*) echo "$3" > "$STAND/loaded"; echo 'Loaded image: tether-hub:proof' ;;
  'image inspect --format') sed 's/.*hub-\\(.*\\)\\.tar/\\1/' "$STAND/loaded" ;;
  'tag '*) ;;
  'push '*)
    letter=a; [[ $2 != *-arm64 ]] || letter=b
    printf 'digest: sha256:%s size: 1\\n' "$(printf "%064d" 0 | tr 0 $letter)" ;;
esac
`

function stand(t) {
    const folder = mkdtempSync(join(tmpdir(), 'tether-linux-release-'))
    t.after(() => rmSync(folder, { recursive: true, force: true }))
    for (const name of ['bin', 'release', 'starter', 'registry', 'dist']) mkdirSync(join(folder, name))
    for (const [name, text] of [['gh', gh], ['docker', docker], ['sign_update', signUpdate], ['check-signature', checkSignature]]) {
        writeFileSync(join(folder, 'bin', name), text)
        chmodSync(join(folder, 'bin', name), 0o755)
    }
    writeFileSync(join(folder, 'dist', archive), 'built ' + archive)
    // Intermediate CLI archives must never be published, even when present.
    for (const arch of ['x86_64', 'aarch64']) {
        writeFileSync(join(folder, 'dist', `tether-fleet-1.2.3-${arch}-unknown-linux-musl.tar.gz`), 'internal')
    }
    const run = (script, args, env = {}) => spawnSync('bash', [join(scripts, script), ...args], {
        cwd: folder, encoding: 'utf8', timeout: 20_000,
        env: { PATH: `${join(folder, 'bin')}:${process.env.PATH}`, STAND: folder, HOME: folder, ...env },
    })
    const release = () => Object.fromEntries(readdirSync(join(folder, 'release')).sort()
        .map(name => [name, readFileSync(join(folder, 'release', name), 'utf8')]))
    const calls = () => existsSync(join(folder, 'calls')) ? readFileSync(join(folder, 'calls'), 'utf8') : ''
    const sign = (env, tag = 'v1.2.3') => run('sign-release.sh', [tag], {
        TETHER_SIGN_UPDATE: join(folder, 'bin', 'sign_update'),
        TETHER_CHECK_SIGNATURE: join(folder, 'bin', 'check-signature'), ...env,
    })
    return { folder, run, release, calls, sign, upload: env => run('publish-release.sh', ['v1.2.3', 'dist'], env) }
}

test('the Linux launchers select the native program and preserve arguments through a symlink', t => {
    const { folder } = stand(t)
    const root = join(folder, 'Tether Linux')
    mkdirSync(join(root, 'bin'), { recursive: true })
    const uname = join(folder, 'bin', 'uname')
    writeFileSync(uname, '#!/bin/sh\necho "$MACHINE"\n')
    chmodSync(uname, 0o755)
    for (const command of ['tether-hub', 'tether-fleet']) {
        const launcher = join(root, 'bin', command)
        copyFileSync(join(scripts, 'linux-launcher.sh'), launcher)
        const link = join(folder, command)
        symlinkSync(launcher, link)
        const run = machine => spawnSync(link, ['one two', '--flag'], {
            encoding: 'utf8',
            env: { PATH: `${folder}/bin:${process.env.PATH}`, MACHINE: machine },
        })
        for (const [machine, arch] of [['x86_64', 'x64'], ['aarch64', 'arm64']]) {
            mkdirSync(join(root, arch, 'bin'), { recursive: true })
            const binary = join(root, arch, 'bin', command)
            writeFileSync(binary, `#!/bin/sh\necho "${arch} ${command} $# $1 $2"\n`)
            chmodSync(binary, 0o755)
            const result = run(machine)
            assert.equal(result.status, 0, result.stderr)
            assert.equal(result.stdout, `${arch} ${command} 2 one two --flag\n`)
        }
        const unsupported = run('riscv64')
        assert.equal(unsupported.status, 1)
        assert.match(unsupported.stderr, /requires x64 or ARM64 Linux/)
    }
})

test('only the universal archive and its SHA256SUMS are added to a release, once', t => {
    const s = stand(t)
    const first = s.upload()
    assert.equal(first.status, 0, first.stderr)
    assert.deepEqual(Object.keys(s.release()), ['SHA256SUMS', archive])
    const digest = createHash('sha256').update('built ' + archive).digest('hex')
    assert.equal(s.release().SHA256SUMS, `${digest}  ${archive}\n`)
    const uploads = s.calls().match(/release upload \S+ \S+/g)
    assert.equal(uploads.length, 2)
    assert.ok(uploads.at(-1).endsWith('SHA256SUMS'), 'the list of checksums goes last')
    assert.ok(!s.calls().includes('--clobber'))

    const again = s.upload()
    assert.equal(again.status, 0, again.stderr)
    assert.equal(s.calls().match(/release upload/g).length, 2)
})

test('a missing universal package stops publication even with both internal archives', t => {
    const s = stand(t)
    rmSync(join(s.folder, 'dist', archive))
    const result = s.upload()
    assert.equal(result.status, 1)
    assert.match(result.stderr, /tether-1\.2\.3-linux\.tar\.gz is missing/)
    assert.equal(s.calls(), '')
})

test('an upload that stopped halfway is finished by running it again', t => {
    const s = stand(t)
    assert.notEqual(s.upload({ FAIL_UPLOAD: 'SHA256SUMS' }).status, 0)
    assert.deepEqual(Object.keys(s.release()), [archive])
    const again = s.upload()
    assert.equal(again.status, 0, again.stderr)
    assert.deepEqual(Object.keys(s.release()), ['SHA256SUMS', archive])
})

test('a file with other content, or half a file, stops the upload before it adds anything', t => {
    for (const name of [archive, 'SHA256SUMS']) {
        const s = stand(t)
        writeFileSync(join(s.folder, 'release', name), 'something else')
        const result = s.upload()
        assert.equal(result.status, 1)
        assert.match(result.stderr, new RegExp(`has another ${name} already`))
        assert.deepEqual(s.release(), { [name]: 'something else' })
    }
    const s = stand(t)
    writeFileSync(join(s.folder, 'release', archive), '')
    writeFileSync(join(s.folder, 'starter', archive), '')
    const result = s.upload()
    assert.equal(result.status, 1)
    assert.match(result.stderr, /unfinished upload/)
    assert.ok(!s.calls().includes('release upload'))
})

test('the checksums of a release are signed once its archive matches them', t => {
    const s = stand(t)
    assert.equal(s.upload().status, 0)
    const first = s.sign()
    assert.equal(first.status, 0, first.stderr)
    assert.deepEqual(Object.keys(s.release()), ['SHA256SUMS', 'SHA256SUMS.sig', archive])
    assert.equal(s.release()['SHA256SUMS.sig'], `release+/${s.release().SHA256SUMS.length}==\n`)
    assert.match(s.calls(), /sign_update \S+\/SHA256SUMS\n/)

    const again = s.sign()
    assert.equal(again.status, 0, again.stderr)
    assert.match(again.stdout, /already/)
    assert.equal(s.calls().match(/release upload \S+ \S+SHA256SUMS\.sig/g).length, 1)

    const keyFile = s.sign({ TETHER_SPARKLE_KEY_FILE: '/Users/someone/key' })
    assert.equal(keyFile.status, 0, keyFile.stderr)
    assert.match(s.calls(), /sign_update --ed-key-file \/Users\/someone\/key \S+\/SHA256SUMS\n/)
})

test('nothing is signed or added for a release that is not what its checksums say', t => {
    const signed = s => s.calls().includes('sign_update')
    const uploaded = s => /release upload \S+ \S+\.sig/.test(s.calls())

    let s = stand(t)
    assert.match(s.sign().stderr, /no SHA256SUMS/)
    assert.equal(s.upload().status, 0)
    writeFileSync(join(s.folder, 'release', archive), 'replaced after the build')
    const changed = s.sign()
    assert.equal(changed.status, 1)
    assert.match(changed.stderr, /does not match its SHA256SUMS/)
    assert.ok(!signed(s))

    for (const list of ['', `${'0'.repeat(64)}  ${archive}\n`.repeat(2), `${'0'.repeat(64)}  other.tar.gz\n`]) {
        s = stand(t)
        assert.equal(s.upload().status, 0)
        writeFileSync(join(s.folder, 'release', 'SHA256SUMS'), list)
        const result = s.sign()
        assert.equal(result.status, 1)
        assert.match(result.stderr, /does not list tether-1\.2\.3-linux\.tar\.gz and nothing else/)
        assert.ok(!signed(s))
    }

    // A key that is not the release key, and a tool that cannot sign.
    for (const [by, message] of [['another', /not one tether-fleet accepts/], ['nobody', /could not sign/]]) {
        s = stand(t)
        assert.equal(s.upload().status, 0)
        const result = s.sign({ SIGNED_BY: by })
        assert.equal(result.status, 1)
        assert.match(result.stderr, message)
        assert.ok(!uploaded(s))
    }

    s = stand(t)
    assert.equal(s.upload().status, 0)
    writeFileSync(join(s.folder, 'release', 'SHA256SUMS.sig'), 'someone else\n')
    const other = s.sign()
    assert.equal(other.status, 1)
    assert.match(other.stderr, /another SHA256SUMS\.sig already/)
    assert.equal(s.release()['SHA256SUMS.sig'], 'someone else\n')

    assert.equal(stand(t).sign({}, 'latest').status, 64)
})

test('no release, a tag that is no version and a missing archive upload nothing', t => {
    const s = stand(t)
    for (const tag of ['v1.2.3-rc1', 'v1.2', '1.2.3', 'v1.2.3\nv1.2.4', 'v1.2.3;id']) {
        assert.equal(s.run('publish-release.sh', [tag, 'dist']).status, 64, tag)
    }
    rmSync(join(s.folder, 'release'), { recursive: true })
    const none = s.upload()
    assert.equal(none.status, 1)
    assert.match(none.stderr, /there is no release v1\.2\.3/)
    rmSync(join(s.folder, 'dist', archive))
    assert.match(s.upload().stderr, /is missing/)
    assert.ok(!s.calls().includes('release upload'))
})

function image(t, version, releases, env) {
    const s = stand(t)
    writeFileSync(join(s.folder, 'releases.txt'), releases.join('\n') + '\n')
    for (const arch of ['amd64', 'arm64']) writeFileSync(join(s.folder, `hub-${arch}.tar`), arch)
    const publish = extra => s.run('publish-image.sh',
        ['registry.example.com/owner/tether-hub', version, 'releases.txt', 'hub-amd64.tar', 'hub-arm64.tar'],
        { ...env, ...extra })
    const tags = () => readdirSync(join(s.folder, 'registry')).sort()
    return { ...s, publish, tags }
}

test('the image takes latest and its line only when it is the newest of them', t => {
    for (const [version, releases, tags] of [
        ['1.2.3', ['v1.2.3', 'v1.2.2', 'v0.9.0', 'cli-v9.0.0'], ['1.2', '1.2.3', 'latest']],
        ['1.2.3', ['v1.10.0', 'v1.2.3'], ['1.2', '1.2.3']],
        ['1.2.3', ['v1.2.10', 'v1.2.3'], ['1.2.3']],
        // A pre-release is not in the list of releases.
        ['2.0.0', ['v1.2.3'], ['2.0.0']],
        ['1.2.3', [], ['1.2.3']],
    ]) {
        const s = image(t, version, releases)
        const result = s.publish()
        assert.equal(result.status, 0, result.stderr)
        assert.deepEqual(s.tags(), tags, `${version} among ${releases}`)
    }
})

test('a published version is never pushed again, and a second run completes its tags', t => {
    const s = image(t, '1.2.3', ['v1.2.3'])
    writeFileSync(join(s.folder, 'registry', '1.2.3'), 'amd64 arm64\n')
    const result = s.publish()
    assert.equal(result.status, 0, result.stderr)
    assert.match(result.stdout, /published already/)
    assert.deepEqual(s.tags(), ['1.2', '1.2.3', 'latest'])
    assert.doesNotMatch(s.calls(), /^(push|load) /m)
})

test('an explicitly missing manifest or package allows the first push', t => {
    for (const reason of ['manifest unknown', 'name unknown']) {
        const s = image(t, '1.2.3', ['v1.2.3'], {
            REGISTRY_ERROR: 'ERROR: registry.example.com/owner/tether-hub:1.2.3: ' + reason,
        })
        const result = s.publish()
        assert.equal(result.status, 0, result.stderr)
        assert.ok(s.tags().includes('1.2.3'))
    }
})

test('a failed registry lookup cannot authorize a first push', t => {
    for (const error of [
        '500 Internal Server Error', '403 Forbidden', 'denied', 'denied: package not found',
        'registry.example.com/owner/tether-hub:1.2.2: not found',
    ]) {
        const s = image(t, '1.2.3', ['v1.2.3'], { REGISTRY_ERROR: 'ERROR: ' + error })
        const failed = s.publish()
        assert.equal(failed.status, 1, error)
        assert.match(failed.stderr, /cannot tell whether/)
        assert.doesNotMatch(s.calls(), /^(push|load|tag) |imagetools create/m)
    }
})

test('an image that lacks a processor type is left alone', t => {
    const half = image(t, '1.2.3', ['v1.2.3'])
    writeFileSync(join(half.folder, 'registry', '1.2.3'), 'amd64\n')
    const refused = half.publish()
    assert.equal(refused.status, 1)
    assert.match(refused.stderr, /without both processor types/)
    assert.doesNotMatch(half.calls(), /^(push|load) |imagetools create/m)
})

test('changes to the flow action exercise the combined download on both Linux runners', () => {
    const workflow = readFileSync(join(scripts, '../../.github/workflows/fleet-linux-programs.yml'), 'utf8')
    const paths = workflow.split('  pull_request:\n')[1].split('  workflow_dispatch:\n')[0]
    assert.ok(paths.includes('".github/actions/fleet-flow/**"'))
    const proof = workflow.split('\n  package-proof:\n')[1].split('\n  release:\n')[0]
    assert.match(proof, /runner: \[ubuntu-24\.04, ubuntu-24\.04-arm\]/)
    const install = proof.indexOf('python3 .github/actions/fleet-flow/test.py --package build/fleet-release "$VERSION"')
    assert.ok(proof.includes('name: program-tether') && install > proof.indexOf('name: program-tether'))
})

test('the Linux runners check source installs on pull requests only', () => {
    const workflow = readFileSync(join(scripts, '../../.github/workflows/fleet-linux-programs.yml'), 'utf8')
    const programs = workflow.split('\n  programs:\n')[1].split('\n  proof:\n')[0]
    for (const runner of ['ubuntu-24.04', 'ubuntu-24.04-arm']) assert.ok(programs.includes('runner: ' + runner + '\n'))
    const source = programs.split('      - name: ').find(step => step.includes('test.py --source "$VERSION"'))
    assert.ok(source)
    assert.match(source, /if: github\.event_name == 'pull_request'\n/)
    assert.ok(source.includes('VERSION: ${{ needs.source.outputs.version }}'))
})

test('source install checks the new program, reuses it on PATH and never falls back after a failed build', t => {
    const { folder } = stand(t)
    const bin = join(folder, 'bin')
    const write = (name, script) => writeFileSync(join(bin, name), '#!/bin/bash\nset -eu\n' + script, { mode: 0o755 })
    write('jq', 'exit 0')
    write('tether-fleet', 'echo fallback >&2; exit 1')
    write('cargo', `
        [[ $PWD -ef "$GITHUB_ACTION_PATH/../../../Core" ]]
        [[ "$*" == "install --locked --jobs 4 --root $6 --path crates/tether-fleet" ]]
        [[ "$6" == "$RUNNER_TEMP"/fleet-cli.* && -d "$6" ]]
        [[ -z \${TETHER_HUB_URL-} && -z \${TETHER_HUB_API_TOKEN-} && -z \${TETHER_HUB_RUN_TOKEN-} ]]
        mkdir "$6/bin"
        cp "$(dirname "$0")/built" "$6/bin/tether-fleet"
    `)
    write('built', `
        if [[ "$*" == --version ]]; then
            echo "version ($INSTALL_CLIENT)" >&2
            echo tether-fleet 1.2.3
        else
            [[ "$1 $2" == "flow check" && $(cat "$3") == 'steps: [back]' ]]
            echo checked >&2
        fi
    `)
    const check = version => spawnSync('python3', ['-B', join(scripts, '../../.github/actions/fleet-flow/test.py'), '--source', version], {
        cwd: folder, encoding: 'utf8', timeout: 10_000,
        env: { PATH: bin + ':' + process.env.PATH, HOME: folder, TMPDIR: folder },
    })
    const installed = check('1.2.3')
    assert.equal(installed.status, 0, installed.stderr)
    assert.match(installed.stderr, /version \(true\)[\s\S]*version \(false\)[\s\S]*checked/)
    const mismatch = check('1.2.4')
    assert.equal(mismatch.status, 1)
    assert.match(mismatch.stderr, /Expected tether-fleet 1\.2\.4 with install=true/)
    assert.doesNotMatch(mismatch.stderr, /fallback|checked/)
    write('cargo', 'echo stopped >&2; exit 19')
    const failed = check('1.2.3')
    assert.equal(failed.status, 1)
    assert.match(failed.stderr, /stopped/)
    assert.doesNotMatch(failed.stderr, /fallback|checked/)
})

test('before checkout, manual and release runs require a release newer than v0.8.0', t => {
    const workflow = readFileSync(join(scripts, '../../.github/workflows/fleet-linux-programs.yml'), 'utf8')
    const beforeCheckout = workflow.split('      - uses: actions/checkout@')[0]
    const check = beforeCheckout.split('        run: |\n')[1]
    assert.ok(check)
    const output = join(stand(t).folder, 'output')
    function run(tag, event = 'workflow_dispatch') {
        writeFileSync(output, '')
        const result = spawnSync('bash', ['-e', '-c', check], {
            encoding: 'utf8',
            env: { TAG: tag, GITHUB_EVENT_NAME: event, GITHUB_SHA: 'abc123', GITHUB_OUTPUT: output },
        })
        return { ...result, ref: readFileSync(output, 'utf8').trim() }
    }
    for (const tag of ['v0.0.0', 'v0.7.99', 'v0.8.0']) {
        const result = run(tag)
        assert.equal(result.status, 1, tag)
        assert.match(result.stdout, /newer than v0\.8\.0/)
        assert.equal(result.ref, '')
    }
    assert.equal(run('v0.9.0-rc1').status, 1)
    for (const tag of ['v0.8.1', 'v0.10.0', 'v1.0.0']) {
        assert.equal(run(tag).ref, 'ref=refs/tags/' + tag)
    }
    assert.equal(run('v1.2.3', 'release').ref, 'ref=refs/tags/v1.2.3')
    assert.equal(run('v1.2.3-rc1', 'release').status, 1)
    assert.equal(run('', 'pull_request').ref, 'ref=abc123')
})

test('the independent consumer checks the exact action, release and checksum in the guide', () => {
    const root = join(scripts, '../..')
    const guide = readFileSync(join(root, 'docs/flows.md'), 'utf8')
    const run = readFileSync(join(root, '.github/workflows/fleet-flow-consumer.yml'), 'utf8')
    const pinned = guide.match(/uses: ldakhoa\/tether\/\.github\/actions\/fleet-flow@([a-f0-9]{40})\n[\s\S]*?version: '(\d+\.\d+\.\d+)'\n\s+sha256: '([a-f0-9]{64})'/)
    assert.ok(pinned)
    assert.ok(run.includes('ref: ' + pinned[1]))
    assert.ok(run.includes("RELEASE_VERSION: '" + pinned[2] + "'"))
    assert.ok(run.includes("RELEASE_SHA256: '" + pinned[3] + "'"))
    assert.match(run, /runner: \[ubuntu-24\.04, ubuntu-24\.04-arm\]/)
    assert.match(run, /"\$client" flow check /)
    assert.match(run, /python3 "\$action\/test.py" "\$client"/)
    assert.doesNotMatch(run, /contents: write|packages: write|workflow_dispatch|pull_request_target/)
})
