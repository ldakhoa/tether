// Offline inert fixture tests for the three P1 browser boot interruption fixes:
// 1. Exact host ID + device ID + derived inventory key + unique route parameters before Start and on readback.
// 2. iOS browser hold enforcement using the simulator UDID while preserving simulator boot timing.
// 3. Fresh Android child + announcement recheck immediately after the last async checks and before SIGKILL,
//    plus rejection of observed completion and qualified wording where native completion is not directly reported.
import assert from 'node:assert/strict'
import { createHash } from 'node:crypto'
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'
import test from 'node:test'
import {
    checkBrowserBoot,
    escapeCssString,
    fleetOpenControlSpec,
    inspectFleetOpenControls,
    parseFleetDeviceRoute,
    selectFleetOpenControl,
    showsOwnedScreen,
} from './fleet-browser.mjs'
import {
    assertFreshAndroidBoot,
    assertHeldBrowserSession,
    bootStageCount,
    confirmBootInterrupted,
    fleetDeviceSessionId,
    resolvePinnedBootTarget,
    simulatorBootWindow,
    verifyQuarantine,
} from './fleet-shutdown.mjs'
import {
    ANDROID_BOOT_LOSS_RECEIPT_KIND,
    ANDROID_BOOT_LOSS_RECEIPT_SCHEMA,
} from './android-boot-receipt.mjs'

const HOST_ID = 'host-alpha'
const OTHER_HOST_ID = 'host-beta'
const HOST_NAME = 'Demo'
const AVD = 'TetherTest-Flow-01234567-abc'
const OTHER_AVD = 'TetherTest-Flow-89abcdef-def'
const SIM_UDID = '00000000-0000-0000-0000-00000000A001'
const OTHER_SIM_UDID = '00000000-0000-0000-0000-00000000A002'
const SIM_NAME = 'TetherTest-Flow-01234567-def'
const MEMBER_ID = 'm_qa_expected'
const OTHER_MEMBER_ID = 'm_other_member'
const BROWSER_SESSION = '11111111-2222-4333-8444-555555555555'
const OTHER_BROWSER_SESSION = '99999999-8888-4777-8666-555555555555'
const PID = 42011
const OTHER_PID = 42012
const DAEMON_PID = 41990
const ORIGIN = 'http://127.0.0.1:49998'

function makeSandbox(t) {
    const root = mkdtempSync(join(tmpdir(), 'tether-browser-boot-'))
    const home = join(root, 'home')
    const tmp = join(root, 'tmp')
    const avdHome = join(root, 'avd')
    const homeRunning = join(home, 'Library/Caches/TemporaryItems/avd/running')
    const tmpRunning = join(tmp, 'avd/running')
    mkdirSync(homeRunning, { recursive: true })
    mkdirSync(tmpRunning, { recursive: true })
    mkdirSync(avdHome, { recursive: true })
    t.after(() => rmSync(root, { recursive: true, force: true }))
    return {
        root,
        home,
        tmp,
        avdHome,
        homeRunning,
        tmpRunning,
        env: { HOME: home, TMPDIR: tmp, ANDROID_AVD_HOME: avdHome },
        receiptPath: join(avdHome, 'browser-boot-loss.json'),
    }
}

function sdkAnnouncement({ avd = AVD, serial = '5600', adb = '5601', grpc = '8600', name = avd } = {}) {
    return [
        `port.serial=${serial}`,
        `port.adb=${adb}`,
        `avd.name=${name}`,
        `avd.dir=/Users/someone/.android/avd/${avd}.avd/`,
        `avd.id=${avd}`,
        `grpc.port=${grpc}`,
    ].join('\n') + '\n'
}

function writeAnnouncement(dir, pid, body = sdkAnnouncement()) {
    const file = join(dir, `pid_${pid}.ini`)
    writeFileSync(file, body, { mode: 0o600 })
    return file
}

function heldSession(overrides = {}) {
    return {
        id: BROWSER_SESSION,
        state: 'held',
        holder: 'member',
        member: { id: MEMBER_ID, name: 'QA' },
        since: 1700000000,
        ...overrides,
    }
}

function makeHost(id, name, devices) {
    return { id, name, devices }
}

// Minimal fixture DOM with a CSS Syntax Level 3 attribute-selector parser
// (including string hex escapes such as "\a " for literal newlines and rejection
// of unescaped newlines in quoted strings) so both direct unit tests and the
// agent-browser stub execute fleet-browser.mjs's actual selector logic.
function createFixtureDocument(nodes = [], bodyText = '') {
    function parseCssString(src, start) {
        const quote = src[start]
        if (quote !== '"' && quote !== "'") throw new SyntaxError('Expected quoted CSS string')
        let i = start + 1
        let out = ''
        while (i < src.length) {
            const ch = src[i]
            if (ch === '\n' || ch === '\r' || ch === '\f') {
                throw new SyntaxError('Invalid CSS selector: unescaped newline in string')
            }
            if (ch === quote) return { value: out, next: i + 1 }
            if (ch === '\\') {
                i++
                if (i >= src.length) throw new SyntaxError('Invalid CSS selector: trailing backslash')
                if (/^[0-9a-fA-F]$/.test(src[i])) {
                    let hex = ''
                    while (i < src.length && hex.length < 6 && /^[0-9a-fA-F]$/.test(src[i])) {
                        hex += src[i++]
                    }
                    if (src[i] === '\r' && src[i + 1] === '\n') i += 2
                    else if (src[i] === ' ' || src[i] === '\t' || src[i] === '\n' || src[i] === '\r' || src[i] === '\f') i++
                    const cp = parseInt(hex, 16)
                    out += cp === 0 || cp > 0x10ffff ? '\uFFFD' : String.fromCodePoint(cp)
                } else {
                    out += src[i++]
                }
            } else {
                out += ch
                i++
            }
        }
        throw new SyntaxError('Invalid CSS selector: unterminated string')
    }

    function splitTopLevel(selector, sep) {
        const parts = []
        let depth = 0
        let quote = null
        let start = 0
        for (let i = 0; i < selector.length; i++) {
            const ch = selector[i]
            if (quote) {
                if (ch === '\\') { i++; continue }
                if (ch === quote) quote = null
                continue
            }
            if (ch === '"' || ch === "'") quote = ch
            else if (ch === '[' || ch === '(') depth++
            else if (ch === ']' || ch === ')') depth--
            else if (ch === sep && depth === 0) {
                parts.push(selector.slice(start, i).trim())
                start = i + 1
            }
        }
        parts.push(selector.slice(start).trim())
        return parts
    }

    function matchesCompound(el, raw) {
        const sel = raw.trim()
        if (!sel) throw new SyntaxError('Empty CSS selector')
        let i = 0
        if (/^[a-zA-Z*]/.test(sel[i])) {
            let tag = ''
            while (i < sel.length && /[a-zA-Z0-9_-]/.test(sel[i])) tag += sel[i++]
            if (tag !== '*' && el.tagName !== tag.toUpperCase()) return false
        }
        while (i < sel.length) {
            const ch = sel[i]
            if (ch === '#') {
                i++
                let id = ''
                while (i < sel.length && /[a-zA-Z0-9_-]/.test(sel[i])) id += sel[i++]
                if (el.getAttribute('id') !== id) return false
            } else if (ch === '[') {
                i++
                let attr = ''
                while (i < sel.length && /[a-zA-Z0-9_-]/.test(sel[i])) attr += sel[i++]
                if (!attr) throw new SyntaxError('Invalid attribute selector')
                if (sel[i] === ']') {
                    i++
                    if (!el.hasAttribute(attr)) return false
                } else if (sel[i] === '=') {
                    i++
                    const parsed = parseCssString(sel, i)
                    i = parsed.next
                    if (sel[i] !== ']') throw new SyntaxError('Expected ] in attribute selector')
                    i++
                    if (el.getAttribute(attr) !== parsed.value) return false
                } else {
                    throw new SyntaxError('Unsupported attribute operator in ' + sel)
                }
            } else if (sel.startsWith(':disabled', i)) {
                i += ':disabled'.length
                if (!(el.disabled || el.hasAttribute('disabled') || el.inDisabledFieldset)) return false
            } else if (sel.startsWith(':not(', i)) {
                i += ':not('.length
                let depth = 1
                let quote = null
                const innerStart = i
                while (i < sel.length && depth > 0) {
                    const c = sel[i]
                    if (quote) {
                        if (c === '\\') { i += 2; continue }
                        if (c === quote) quote = null
                        i++
                        continue
                    }
                    if (c === '"' || c === "'") quote = c
                    else if (c === '(') depth++
                    else if (c === ')') depth--
                    if (depth > 0) i++
                }
                if (depth !== 0) throw new SyntaxError('Unterminated :not(')
                const inner = sel.slice(innerStart, i)
                i++
                if (matchesSelectorList(el, inner)) return false
            } else {
                throw new SyntaxError('Unsupported CSS selector syntax at: ' + sel.slice(i))
            }
        }
        return true
    }

    function matchesSelectorList(el, selector) {
        return splitTopLevel(selector, ',').some(part => matchesCompound(el, part))
    }

    const elements = nodes.map(spec => {
        const attrs = new Map(Object.entries(spec.attrs ?? {}))
        let measured = false
        const el = {
            tagName: (spec.tag ?? 'button').toUpperCase(),
            inDisabledFieldset: Boolean(spec.inDisabledFieldset),
            offsetWidth: spec.offsetWidth ?? 0,
            offsetHeight: spec.offsetHeight ?? 0,
            innerText: spec.text ?? '',
            getBoundingClientRect() {
                const x = measured && spec.moving ? 32 : 0
                measured = true
                return { x, y: 0, width: el.offsetWidth, height: el.offsetHeight }
            },
            contains(node) { return node === el || node?.parent === el },
            querySelector(sel) { return createFixtureDocument(spec.children).querySelector(sel) },
            get disabled() { return attrs.has('disabled') },
            getAttribute(name) { return attrs.has(name) ? String(attrs.get(name)) : null },
            hasAttribute(name) { return attrs.has(name) },
            matches(sel) { return matchesSelectorList(el, sel) },
        }
        return el
    })
    return {
        readyState: 'complete',
        elementFromPoint() {
            const index = elements.findIndex(el => el.getAttribute('id') === 'stage-button')
            if (index < 0 || nodes[index].covered) return null
            return { parent: elements[index] }
        },
        addEventListener() {},
        querySelectorAll(sel) { return elements.filter(el => matchesSelectorList(el, sel)) },
        querySelector(sel) { return elements.find(el => matchesSelectorList(el, sel)) ?? null },
        body: { innerText: bodyText },
    }
}

function reactOpenNode({
    hostId = HOST_ID,
    deviceId = AVD,
    name = deviceId,
    hostName = HOST_NAME,
    listItem = 'main',
    listKey = `device:${hostId}\n${deviceId}`,
    tag = 'button',
    disabled = false,
    ariaDisabled = false,
    inDisabledFieldset = false,
} = {}) {
    const attrs = {
        type: 'button',
        'data-slot': 'button',
        'aria-label': `Open ${name} on ${hostName}`,
    }
    if (listItem != null) attrs['data-list-item'] = listItem
    if (listKey != null) attrs['data-list-key'] = listKey
    if (disabled) attrs.disabled = ''
    if (ariaDisabled) {
        attrs['aria-disabled'] = 'true'
        attrs['data-disabled'] = ''
    }
    return { tag, attrs, text: 'Open', inDisabledFieldset }
}

function reactFavoriteNode({ hostId = HOST_ID, deviceId = AVD, name = deviceId, hostName = HOST_NAME } = {}) {
    return {
        tag: 'button',
        attrs: {
            type: 'button',
            'data-slot': 'button',
            'data-list-key': `favorite:${hostId}\n${deviceId}`,
            'aria-label': `Favorite ${name} on ${hostName}`,
            'aria-pressed': 'false',
        },
        text: '',
    }
}

function reactSelectNode({ hostId = HOST_ID, deviceId = AVD } = {}) {
    return {
        tag: 'button',
        attrs: {
            type: 'button',
            'data-list-item': 'main',
            'data-list-key': `select:${hostId}\n${deviceId}`,
        },
        text: '',
    }
}

function fallbackOpenNode({
    hostId = HOST_ID,
    deviceId = AVD,
    dataKey = `open:${hostId}:${deviceId}`,
    tag = 'button',
    disabled = false,
    inDisabledFieldset = false,
} = {}) {
    const attrs = { type: 'button', 'data-key': dataKey }
    if (disabled) attrs.disabled = ''
    return { tag, attrs, text: 'Open', inDisabledFieldset }
}

function startButtonNode(name = AVD) {
    return { tag: 'button', attrs: { id: 'stage-button', title: `Start ${name}` },
        text: 'Start', offsetWidth: 80, offsetHeight: 28 }
}

function makeBrowserStub(t, sandbox, stateFile) {
    const bin = join(sandbox.root, 'bin')
    mkdirSync(bin, { recursive: true })
    const stub = join(bin, 'agent-browser')
    writeFileSync(stub, `#!/usr/bin/env node
const { appendFileSync, readFileSync, writeFileSync } = require('node:fs');
const vm = require('node:vm');
const createFixtureDocument = ${createFixtureDocument.toString()};
const args = process.argv.slice(2);
const state = JSON.parse(readFileSync(${JSON.stringify(stateFile)}, 'utf8'));
if (state.logFile) appendFileSync(state.logFile, JSON.stringify(args) + '\\n');
const persist = () => writeFileSync(${JSON.stringify(stateFile)}, JSON.stringify(state));

function currentDomNodes() {
    if (Array.isArray(state.dom)) return state.dom;
    return [];
}

if (args.includes('eval')) {
    let input = '';
    process.stdin.setEncoding('utf8');
    process.stdin.on('data', c => input += c);
    process.stdin.on('end', () => {
        if (input.includes('POST')) {
            process.stdout.write('200');
            return;
        }
        let href = state.href;
        if (input === 'location.href' && Array.isArray(state.hrefSequence) && state.hrefSequence.length > 0) {
            href = state.hrefSequence.shift();
            persist();
        }
        let domNodes = currentDomNodes();
        if (input.includes('querySelectorAll') && Array.isArray(state.domSequence) && state.domSequence.length > 0) {
            domNodes = state.domSequence.shift();
            state.dom = domNodes;
            persist();
        }
        const document = createFixtureDocument(domNodes, state.bodyText ?? '');
        document.__fleetStart = state.startDelivered;
        const location = new URL(href);
        const fetch = async () => ({
            ok: !state.offline,
            json: async () => ({ member_id: state.memberId }),
        });
        Promise.resolve(vm.runInNewContext(input, { document, location, fetch, URL, requestAnimationFrame: fn => fn() }))
            .then(value => process.stdout.write(JSON.stringify(value ?? null)));
    });
} else if (args.includes('click') && !args.includes('find')) {
    const selector = args[args.indexOf('click') + 1];
    const document = createFixtureDocument(currentDomNodes(), state.bodyText ?? '');
    const matches = document.querySelectorAll(selector);
    if (matches.length !== 1) {
        process.stderr.write('click matched ' + matches.length + ' elements for ' + selector + '\\n');
        process.exit(1);
    }
    const target = matches[0];
    if (target.matches(':disabled, [aria-disabled="true"]')) {
        process.stderr.write('click target is disabled: ' + selector + '\\n');
        process.exit(1);
    }
    if (state.clickedFile) {
        appendFileSync(state.clickedFile, JSON.stringify({
            selector,
            tagName: target.tagName,
            id: target.getAttribute('id'),
            dataListItem: target.getAttribute('data-list-item'),
            dataListKey: target.getAttribute('data-list-key'),
            dataKey: target.getAttribute('data-key'),
            ariaLabel: target.getAttribute('aria-label'),
        }) + '\\n');
    }
    if (state.clickHref && target.getAttribute('id') !== 'stage-button') {
        state.href = state.clickHref;
        if (Array.isArray(state.afterOpenDom)) state.dom = state.afterOpenDom;
        persist();
    } else if (state.startHref && target.getAttribute('id') === 'stage-button') {
        state.href = state.startHref;
        persist();
    } else if (target.getAttribute('id') === 'stage-button') {
        state.startDelivered = !state.miss;
        if (state.afterStart) state.dom = state.afterStart;
        persist();
    }
    process.stdout.write('ok');
} else if (args.includes('fill') && state.fillHref) {
    state.href = state.fillHref;
    persist();
    process.stdout.write('ok');
} else {
    process.stdout.write('ok');
}
`, { mode: 0o700 })
    const savedPath = process.env.PATH
    process.env.PATH = bin + ':' + savedPath
    t.after(() => { process.env.PATH = savedPath })
}

test('fleetDeviceSessionId matches Rust secrets::hash("fleet-device:<host>/<device>")', () => {
    const expected = createHash('sha256').update(`fleet-device:${HOST_ID}/${AVD}`).digest('base64url')
    assert.equal(fleetDeviceSessionId(HOST_ID, AVD), expected)
    assert.doesNotMatch(expected, /=/)
    assert.equal(expected.length, 43)
    assert.notEqual(fleetDeviceSessionId(HOST_ID, AVD), fleetDeviceSessionId(HOST_ID, 'emulator-5600'))
    assert.notEqual(fleetDeviceSessionId(HOST_ID, AVD), fleetDeviceSessionId(OTHER_HOST_ID, AVD))
    assert.throws(() => fleetDeviceSessionId('', AVD), /invalid boot host/)
    assert.throws(() => fleetDeviceSessionId('host/slash', AVD), /invalid boot host/)
    assert.throws(() => fleetDeviceSessionId(HOST_ID, ' ' + AVD), /invalid boot device/)
})

test('resolvePinnedBootTarget rejects same-name substitution, emulator serial and wrong host ID', () => {
    const avdKey = fleetDeviceSessionId(HOST_ID, AVD)
    const simKey = fleetDeviceSessionId(HOST_ID, SIM_UDID)

    // Renamed Android AVD still resolves by exact hostId + AVD ID + inventory key.
    const hosts = [
        makeHost(OTHER_HOST_ID, HOST_NAME, [
            { id: AVD, name: AVD, state: 'booting', session: heldSession() },
        ]),
        makeHost(HOST_ID, HOST_NAME, [
            { id: 'emulator-5600', name: AVD, originalName: AVD, state: 'booting', session: heldSession() },
            { id: AVD, name: 'Renamed Phone', originalName: AVD, state: 'booting', session: heldSession() },
            { id: SIM_UDID, name: 'Renamed Sim', originalName: SIM_NAME, state: 'booting', session: heldSession() },
        ]),
    ]
    assert.deepEqual(
        resolvePinnedBootTarget(hosts, { hostName: HOST_NAME, deviceId: AVD, inventorySessionId: avdKey }),
        { hostId: HOST_ID, hostName: HOST_NAME, deviceId: AVD, inventorySessionId: avdKey },
    )
    assert.deepEqual(
        resolvePinnedBootTarget(hosts, { hostName: HOST_NAME, deviceId: SIM_UDID, inventorySessionId: simKey }),
        { hostId: HOST_ID, hostName: HOST_NAME, deviceId: SIM_UDID, inventorySessionId: simKey },
    )

    // Emulator serial cannot satisfy the AVD key.
    assert.throws(
        () => resolvePinnedBootTarget(hosts, { hostName: HOST_NAME, deviceId: 'emulator-5600', inventorySessionId: avdKey }),
        /missing boot session/,
    )
    // Wrong host name is rejected even with matching hostId/deviceId.
    assert.throws(
        () => resolvePinnedBootTarget(hosts, { hostName: 'OtherMac', deviceId: AVD, inventorySessionId: avdKey }),
        /missing boot session/,
    )
    // Duplicate matching entries fail as ambiguous.
    assert.throws(
        () => resolvePinnedBootTarget(
            [
                makeHost(HOST_ID, HOST_NAME, [{ id: AVD, name: AVD }]),
                makeHost(HOST_ID, HOST_NAME, [{ id: AVD, name: AVD }]),
            ],
            { hostName: HOST_NAME, deviceId: AVD, inventorySessionId: avdKey },
        ),
        /ambiguous boot session/,
    )
})

test('parseFleetDeviceRoute enforces origin, exact host path and unique device/session parameters', () => {
    const valid = `${ORIGIN}/h/${HOST_ID}/?device=${encodeURIComponent(AVD)}&session=${BROWSER_SESSION}`
    assert.deepEqual(
        parseFleetDeviceRoute(valid, { origin: ORIGIN, hostId: HOST_ID, deviceId: AVD, requireSession: true }),
        { hostId: HOST_ID, deviceId: AVD, sessionId: BROWSER_SESSION },
    )
    // Percent-encoded host ID decodes to exact match.
    assert.deepEqual(
        parseFleetDeviceRoute(
            `${ORIGIN}/h/host%2Dalpha/?device=${encodeURIComponent(AVD)}&session=${BROWSER_SESSION}`,
            { origin: ORIGIN, hostId: HOST_ID, deviceId: AVD, requireSession: true },
        ),
        { hostId: HOST_ID, deviceId: AVD, sessionId: BROWSER_SESSION },
    )
    // Missing session returns null when requireSession is true, or sessionId: null before Start.
    const preStart = `${ORIGIN}/h/${HOST_ID}/?device=${encodeURIComponent(AVD)}`
    assert.equal(
        parseFleetDeviceRoute(preStart, { origin: ORIGIN, hostId: HOST_ID, deviceId: AVD, requireSession: true }),
        null,
    )
    assert.deepEqual(
        parseFleetDeviceRoute(preStart, { origin: ORIGIN, hostId: HOST_ID, deviceId: AVD, requireSession: false }),
        { hostId: HOST_ID, deviceId: AVD, sessionId: null },
    )

    const rejected = [
        [`http://127.0.0.1:49999/h/${HOST_ID}/?device=${AVD}&session=${BROWSER_SESSION}`, /unexpected browser boot host/],
        [`${ORIGIN}/h/${OTHER_HOST_ID}/?device=${AVD}&session=${BROWSER_SESSION}`, /unexpected browser boot host/],
        [`${ORIGIN}/h/${HOST_ID}?device=${AVD}&session=${BROWSER_SESSION}`, /unexpected browser boot host/],
        [`${ORIGIN}/h/${HOST_ID}/extra/?device=${AVD}&session=${BROWSER_SESSION}`, /unexpected browser boot host/],
        [`${ORIGIN}/h/${HOST_ID}/?device=${OTHER_AVD}&session=${BROWSER_SESSION}`, /unexpected browser boot device/],
        [`${ORIGIN}/h/${HOST_ID}/?device=${AVD}&device=${AVD}&session=${BROWSER_SESSION}`, /unexpected browser boot device/],
        [`${ORIGIN}/h/${HOST_ID}/?device=%20${AVD}&session=${BROWSER_SESSION}`, /unexpected browser boot device/],
        [`${ORIGIN}/h/${HOST_ID}/?session=${BROWSER_SESSION}`, /unexpected browser boot device/],
        [`${ORIGIN}/h/${HOST_ID}/?device=${AVD}&session=${BROWSER_SESSION}&session=${BROWSER_SESSION}`, /ambiguous browser boot session/],
        [`${ORIGIN}/h/${HOST_ID}/?device=${AVD}&session=${BROWSER_SESSION}&session=${OTHER_BROWSER_SESSION}`, /ambiguous browser boot session/],
        [`${ORIGIN}/h/${HOST_ID}/?device=${AVD}&session=not-a-uuid`, /invalid browser boot session/],
    ]
    for (const [href, pattern] of rejected) {
        assert.throws(
            () => parseFleetDeviceRoute(href, { origin: ORIGIN, hostId: HOST_ID, deviceId: AVD, requireSession: true }),
            pattern,
            href,
        )
    }
})

test('selectFleetOpenControl and escapeCssString match actual React attributes with literal newline and unchanged fallback against fixture DOM', () => {
    // Source alignment with packaged React dashboard (Overview.tsx, fleet.js) and fallback (fleet.js).
    const overviewSource = readFileSync(resolve('Fleet/Web/src/Overview.tsx'), 'utf8')
    const fleetJsSource = readFileSync(resolve('Core/crates/tether-hub/web/fleet.js'), 'utf8')
    assert.match(overviewSource, /data-list-item="main"\s+data-list-key=\{`device:\$\{device\.key\}`\}/)
    assert.match(fleetJsSource, /key:\s*`\$\{host\.id\}\\n\$\{device\.id\}`/)
    assert.match(fleetJsSource, /`open:\$\{host\.id\}:\$\{device\.id\}`/)

    // CSS string escaping preserves literal newline via "\a " and escapes quotes/backslashes.
    assert.equal(escapeCssString(`device:${HOST_ID}\n${AVD}`), `device:${HOST_ID}\\a ${AVD}`)
    assert.equal(escapeCssString(`device:${HOST_ID}\n${SIM_UDID}`), `device:${HOST_ID}\\a ${SIM_UDID}`)
    assert.equal(escapeCssString('a"b\\c\nd'), 'a\\"b\\\\c\\a d')

    // Fixture DOM CSS parser rejects unescaped literal newlines and honors hex-escape trailing space.
    const simDoc = createFixtureDocument([reactOpenNode({ hostId: HOST_ID, deviceId: SIM_UDID, name: SIM_NAME })])
    assert.throws(
        () => simDoc.querySelectorAll(`button[data-list-item="main"][data-list-key="device:${HOST_ID}\n${SIM_UDID}"]`),
        /unescaped newline/,
    )
    // Without the trailing space after \a, hex digits from SIM_UDID ("00000000-...") are consumed into the escape.
    assert.equal(
        simDoc.querySelectorAll(`button[data-list-item="main"][data-list-key="device:${HOST_ID}\\a${SIM_UDID}"]`).length,
        0,
    )
    const simSelected = selectFleetOpenControl(simDoc, { hostId: HOST_ID, deviceId: SIM_UDID })
    assert.equal(simSelected?.renderer, 'react')
    assert.equal(simDoc.querySelectorAll(simSelected.selector).length, 1)

    // Mounted React dashboard with same-name decoys, wrong host/device, favorite/select controls,
    // wrong data-list-item, non-button elements, and wrong key separators.
    const reactDoc = createFixtureDocument([
        reactFavoriteNode({ hostId: HOST_ID, deviceId: AVD }),
        reactSelectNode({ hostId: HOST_ID, deviceId: AVD }),
        reactOpenNode({ hostId: OTHER_HOST_ID, deviceId: AVD, name: AVD }),
        reactOpenNode({ hostId: HOST_ID, deviceId: 'emulator-5600', name: AVD }),
        reactOpenNode({ hostId: HOST_ID, deviceId: AVD, listItem: null }),
        reactOpenNode({ hostId: HOST_ID, deviceId: AVD, listItem: 'apps' }),
        reactOpenNode({ hostId: HOST_ID, deviceId: AVD, tag: 'a' }),
        reactOpenNode({ hostId: HOST_ID, deviceId: AVD, tag: 'div' }),
        reactOpenNode({ hostId: HOST_ID, deviceId: AVD, listKey: `device:${HOST_ID}:${AVD}` }),
        reactOpenNode({ hostId: HOST_ID, deviceId: AVD, listKey: `device:${HOST_ID} ${AVD}` }),
        reactOpenNode({ hostId: HOST_ID, deviceId: AVD, listKey: `device:${HOST_ID}\\n${AVD}` }),
        reactOpenNode({ hostId: HOST_ID, deviceId: AVD, listKey: `device:${HOST_ID}\r\n${AVD}` }),
        reactOpenNode({ hostId: HOST_ID, deviceId: AVD, name: AVD }),
    ])
    const reactSelected = selectFleetOpenControl(reactDoc, { hostId: HOST_ID, deviceId: AVD })
    assert.equal(reactSelected?.renderer, 'react')
    assert.equal(reactSelected.state.total, 1)
    assert.equal(reactSelected.state.enabled, 1)
    assert.equal(reactSelected.state.selectorMatched, true)
    assert.equal(
        reactSelected.selector,
        `button[data-list-item="main"][data-list-key="device:${HOST_ID}\\a ${AVD}"]:not(:disabled):not([aria-disabled="true"])`,
    )
    const reactMatched = reactDoc.querySelectorAll(reactSelected.selector)
    assert.equal(reactMatched.length, 1)
    assert.equal(reactMatched[0].getAttribute('data-list-item'), 'main')
    assert.equal(reactMatched[0].getAttribute('data-list-key'), `device:${HOST_ID}\n${AVD}`)

    // Special characters (quotes and backslashes) in host/device IDs round-trip cleanly.
    const specialHost = 'host-"q"\\1'
    const specialDevice = 'dev-"2"\\x'
    const specialDoc = createFixtureDocument([
        reactOpenNode({ hostId: specialHost, deviceId: specialDevice }),
    ])
    const specialSelected = selectFleetOpenControl(specialDoc, { hostId: specialHost, deviceId: specialDevice })
    assert.equal(specialSelected?.renderer, 'react')
    assert.equal(specialDoc.querySelectorAll(specialSelected.selector).length, 1)

    // Unchanged fallback renderer (when React dashboard is not mounted).
    const fallbackDoc = createFixtureDocument([
        fallbackOpenNode({ hostId: OTHER_HOST_ID, deviceId: AVD }),
        fallbackOpenNode({ hostId: HOST_ID, deviceId: 'emulator-5600' }),
        fallbackOpenNode({ hostId: HOST_ID, deviceId: AVD, tag: 'a' }),
        fallbackOpenNode({ hostId: HOST_ID, deviceId: AVD }),
    ])
    const fallbackSelected = selectFleetOpenControl(fallbackDoc, { hostId: HOST_ID, deviceId: AVD })
    assert.equal(fallbackSelected?.renderer, 'fallback')
    assert.equal(fallbackSelected.state.total, 1)
    assert.equal(fallbackSelected.state.enabled, 1)
    assert.equal(
        fallbackSelected.selector,
        `button[data-key="open:${HOST_ID}:${AVD}"]:not(:disabled):not([aria-disabled="true"])`,
    )
    assert.equal(fallbackDoc.querySelectorAll(fallbackSelected.selector).length, 1)

    // Wrong host/device or same-name-only decoys return null.
    const decoyOnlyDoc = createFixtureDocument([
        reactOpenNode({ hostId: OTHER_HOST_ID, deviceId: AVD, name: AVD }),
        reactOpenNode({ hostId: HOST_ID, deviceId: 'emulator-5600', name: AVD }),
        reactFavoriteNode({ hostId: HOST_ID, deviceId: AVD }),
        fallbackOpenNode({ hostId: OTHER_HOST_ID, deviceId: AVD }),
    ])
    assert.equal(selectFleetOpenControl(decoyOnlyDoc, { hostId: HOST_ID, deviceId: AVD }), null)

    // Disabled controls (native disabled, Base UI aria-disabled="true", <fieldset disabled>, disabled fallback)
    // never satisfy the enabled-target requirement.
    const disabledCases = [
        [reactOpenNode({ disabled: true })],
        [reactOpenNode({ ariaDisabled: true })],
        [reactOpenNode({ inDisabledFieldset: true })],
        [fallbackOpenNode({ disabled: true })],
        [fallbackOpenNode({ inDisabledFieldset: true })],
    ]
    const spec = fleetOpenControlSpec(HOST_ID, AVD)
    for (const nodes of disabledCases) {
        const doc = createFixtureDocument(nodes)
        const state = inspectFleetOpenControls(doc, spec)
        assert.equal(state.total, 1)
        assert.equal(state.enabled, 0)
        assert.equal(selectFleetOpenControl(doc, { hostId: HOST_ID, deviceId: AVD }), null)
        assert.equal(doc.querySelectorAll(spec.selectors.react).length, 0)
        assert.equal(doc.querySelectorAll(spec.selectors.fallback).length, 0)
    }

    // Duplicate controls within either renderer or across React + fallback renderers fail closed as ambiguous.
    const duplicateCases = [
        [reactOpenNode(), reactOpenNode()],
        [reactOpenNode(), reactOpenNode({ disabled: true })],
        [reactOpenNode(), reactOpenNode({ ariaDisabled: true })],
        [fallbackOpenNode(), fallbackOpenNode()],
        [fallbackOpenNode(), fallbackOpenNode({ disabled: true })],
        [reactOpenNode(), fallbackOpenNode()],
        [reactOpenNode(), fallbackOpenNode({ disabled: true })],
        [reactOpenNode({ disabled: true }), fallbackOpenNode()],
        [reactOpenNode({ ariaDisabled: true }), fallbackOpenNode()],
        [reactOpenNode({ disabled: true }), fallbackOpenNode({ disabled: true })],
    ]
    for (const nodes of duplicateCases) {
        const doc = createFixtureDocument(nodes)
        assert.throws(
            () => selectFleetOpenControl(doc, { hostId: HOST_ID, deviceId: AVD }),
            /ambiguous browser boot target/,
        )
    }
})

test('browser ownership needs the selected screen and its visible End Session action', () => {
    const screen = { tag: 'canvas', attrs: { id: 'screen' }, offsetWidth: 320, offsetHeight: 480 }
    const end = { tag: 'button', text: 'End Session', offsetWidth: 90, offsetHeight: 28 }
    const bar = action => ({ tag: 'div', attrs: { id: 'session-bar' }, children: [action] })
    const visible = (...nodes) => showsOwnedScreen(createFixtureDocument(nodes, 'Yours'))
    assert.ok(showsOwnedScreen(createFixtureDocument([screen, bar(end)])))
    assert.equal(visible(screen, end), false)
    assert.equal(visible(screen, bar({ ...end, text: 'Take Control…' })), false)
    assert.equal(visible(screen, bar({ ...end, attrs: { disabled: '' } })), false)
    assert.equal(visible(screen, bar({ ...end, offsetWidth: 0 })), false)
    assert.equal(visible({ ...screen, attrs: { id: 'preview' } }, bar(end)), false)
    assert.equal(visible({ ...screen, offsetHeight: 0 }, bar(end)), false)
})

test('checkBrowserBoot pins host and device before Start across React and fallback DOMs and rejects disabled, decoy, duplicate and route-drift cases', async t => {
    const sandbox = makeSandbox(t)
    const stateFile = join(sandbox.root, 'state.json')
    const logFile = join(sandbox.root, 'calls.log')
    const clickedFile = join(sandbox.root, 'clicked.jsonl')
    makeBrowserStub(t, sandbox, stateFile)
    const resetLogs = () => {
        writeFileSync(logFile, '')
        writeFileSync(clickedFile, '')
    }
    const readCalls = () => readFileSync(logFile, 'utf8').trim().split('\n').filter(Boolean).map(line => JSON.parse(line))
    const readClicks = () => readFileSync(clickedFile, 'utf8').trim().split('\n').filter(Boolean).map(line => JSON.parse(line))
    const writeState = state => writeFileSync(stateFile, JSON.stringify({ logFile, clickedFile, ...state }))
    const strictUntil = async (label, fn) => {
        const result = await fn()
        if (!result) throw new Error(`Timed out waiting for ${label}`)
        return result
    }

    // 1. Positive (packaged React dashboard, Android AVD): filters by name and clicks exact
    //    data-list-item="main" + data-list-key="device:<host>\n<device>" despite same-name decoys.
    resetLogs()
    writeState({
        memberId: MEMBER_ID,
        href: `${ORIGIN}/`,
        clickHref: `${ORIGIN}/h/${HOST_ID}/?device=${encodeURIComponent(AVD)}`,
        startHref: `${ORIGIN}/h/${HOST_ID}/?device=${encodeURIComponent(AVD)}&session=${BROWSER_SESSION}`,
        dom: [
            reactFavoriteNode({ hostId: HOST_ID, deviceId: AVD, name: AVD }),
            reactSelectNode({ hostId: HOST_ID, deviceId: AVD }),
            reactOpenNode({ hostId: OTHER_HOST_ID, deviceId: AVD, name: AVD }),
            reactOpenNode({ hostId: HOST_ID, deviceId: 'emulator-5600', name: AVD }),
            reactOpenNode({ hostId: HOST_ID, deviceId: AVD, name: AVD }),
        ],
        afterOpenDom: [startButtonNode(AVD)],
    })
    let received
    await checkBrowserBoot({
        origin: ORIGIN,
        invite: 'synthetic-invite',
        liveName: AVD,
        hostId: HOST_ID,
        deviceId: AVD,
        until: strictUntil,
        interrupt: async session => { received = session },
    })
    assert.equal(received.hostId, HOST_ID)
    assert.equal(received.deviceId, AVD)
    assert.equal(received.memberId, MEMBER_ID)
    assert.equal(received.sessionId, BROWSER_SESSION)
    const reactCalls = readCalls()
    assert.ok(reactCalls.some(args => args.includes('fill') && args.includes('input[aria-label="Find devices"]') && args.includes(AVD)))
    const reactClicks = readClicks()
    assert.equal(reactClicks.length, 2)
    assert.equal(reactClicks[0].dataListItem, 'main')
    assert.equal(reactClicks[0].dataListKey, `device:${HOST_ID}\n${AVD}`)
    assert.equal(
        reactClicks[0].selector,
        `button[data-list-item="main"][data-list-key="device:${HOST_ID}\\a ${AVD}"]:not(:disabled):not([aria-disabled="true"])`,
    )
    assert.equal(reactClicks[1].id, 'stage-button')

    // 2. Positive (packaged React dashboard, iOS simulator UDID starting with hex digit '0'):
    //    verifies "\a " escape does not absorb the leading '0' of the UDID.
    resetLogs()
    writeState({
        memberId: MEMBER_ID,
        href: `${ORIGIN}/`,
        clickHref: `${ORIGIN}/h/${HOST_ID}/?device=${encodeURIComponent(SIM_UDID)}`,
        startHref: `${ORIGIN}/h/${HOST_ID}/?device=${encodeURIComponent(SIM_UDID)}&session=${BROWSER_SESSION}`,
        dom: [
            reactOpenNode({ hostId: HOST_ID, deviceId: OTHER_SIM_UDID, name: SIM_NAME }),
            reactOpenNode({ hostId: OTHER_HOST_ID, deviceId: SIM_UDID, name: SIM_NAME }),
            reactOpenNode({ hostId: HOST_ID, deviceId: SIM_UDID, name: SIM_NAME }),
        ],
        afterOpenDom: [startButtonNode(SIM_NAME)],
    })
    received = undefined
    await checkBrowserBoot({
        origin: ORIGIN,
        invite: 'synthetic-invite',
        liveName: SIM_NAME,
        hostId: HOST_ID,
        deviceId: SIM_UDID,
        until: strictUntil,
        interrupt: async session => { received = session },
    })
    assert.equal(received.hostId, HOST_ID)
    assert.equal(received.deviceId, SIM_UDID)
    assert.equal(received.sessionId, BROWSER_SESSION)
    const simClicks = readClicks()
    assert.equal(simClicks[0].dataListKey, `device:${HOST_ID}\n${SIM_UDID}`)
    assert.equal(
        simClicks[0].selector,
        `button[data-list-item="main"][data-list-key="device:${HOST_ID}\\a ${SIM_UDID}"]:not(:disabled):not([aria-disabled="true"])`,
    )

    // 3. Positive (unchanged fallback renderer): clicks exact open:<hostId>:<deviceId> when no React row exists.
    resetLogs()
    writeState({
        memberId: MEMBER_ID,
        href: `${ORIGIN}/`,
        clickHref: `${ORIGIN}/h/${HOST_ID}/?device=${encodeURIComponent(AVD)}`,
        startHref: `${ORIGIN}/h/${HOST_ID}/?device=${encodeURIComponent(AVD)}&session=${BROWSER_SESSION}`,
        dom: [
            fallbackOpenNode({ hostId: OTHER_HOST_ID, deviceId: AVD }),
            fallbackOpenNode({ hostId: HOST_ID, deviceId: 'emulator-5600' }),
            fallbackOpenNode({ hostId: HOST_ID, deviceId: AVD }),
        ],
        afterOpenDom: [startButtonNode(AVD)],
    })
    received = undefined
    await checkBrowserBoot({
        origin: ORIGIN,
        invite: 'synthetic-invite',
        liveName: AVD,
        hostId: HOST_ID,
        deviceId: AVD,
        until: strictUntil,
        interrupt: async session => { received = session },
    })
    assert.equal(received.hostId, HOST_ID)
    assert.equal(received.deviceId, AVD)
    assert.equal(received.sessionId, BROWSER_SESSION)
    const fallbackClicks = readClicks()
    assert.equal(fallbackClicks[0].dataKey, `open:${HOST_ID}:${AVD}`)
    assert.equal(
        fallbackClicks[0].selector,
        `button[data-key="open:${HOST_ID}:${AVD}"]:not(:disabled):not([aria-disabled="true"])`,
    )

    // 4. Positive (disabled -> enabled recovery on retry): waits while aria-disabled="true", clicks once enabled.
    resetLogs()
    writeState({
        memberId: MEMBER_ID,
        href: `${ORIGIN}/`,
        clickHref: `${ORIGIN}/h/${HOST_ID}/?device=${encodeURIComponent(AVD)}`,
        startHref: `${ORIGIN}/h/${HOST_ID}/?device=${encodeURIComponent(AVD)}&session=${BROWSER_SESSION}`,
        dom: [reactOpenNode({ hostId: HOST_ID, deviceId: AVD, ariaDisabled: true })],
        domSequence: [
            [reactOpenNode({ hostId: HOST_ID, deviceId: AVD, ariaDisabled: true })],
            [reactOpenNode({ hostId: HOST_ID, deviceId: AVD })],
        ],
        afterOpenDom: [startButtonNode(AVD)],
    })
    let pollAttempts = 0
    await checkBrowserBoot({
        origin: ORIGIN,
        invite: 'synthetic-invite',
        liveName: AVD,
        hostId: HOST_ID,
        deviceId: AVD,
        until: async (label, fn) => {
            for (let i = 0; i < 3; i++) {
                if (label === 'target open control') pollAttempts++
                const value = await fn()
                if (value) return value
            }
            throw new Error(`Timed out waiting for ${label}`)
        },
        interrupt: async () => {},
    })
    assert.equal(pollAttempts, 2)
    assert.equal(readClicks()[0].dataListKey, `device:${HOST_ID}\n${AVD}`)

    // 5. Opening a stopped demo tablet claims it. The session bar can
    // appear after Start and move that button as the page settles.
    const tablet = `${ORIGIN}/h/demo/?device=FAKE-IPAD`
    const assigned = `${tablet}&session=${BROWSER_SESSION}`
    const other = `${tablet}&session=${OTHER_BROWSER_SESSION}`
    const demo = {
        href: assigned,
        bodyText: 'Fake iPad is yours since 10 AM. End Session',
        dom: [
            startButtonNode('Fake iPad'),
            { tag: 'div', attrs: { id: 'session-bar' }, children: [
                { tag: 'button', text: 'End Session', offsetWidth: 90, offsetHeight: 28 },
            ] },
        ],
    }
    const [start, bar] = demo.dom
    const canvas = { tag: 'canvas', attrs: { id: 'screen' }, offsetWidth: 320, offsetHeight: 480 }
    demo.afterStart = [bar, canvas]
    const bootDemo = (until = strictUntil) => checkBrowserBoot({
        origin: ORIGIN,
        invite: 'synthetic-invite',
        until,
        active: async () => true,
        released: async () => true,
    })
    resetLogs()
    writeState({ ...demo, href: tablet })
    let waitedForGrant = false
    await bootDemo(async (label, check) => {
        if (label === 'target start control') {
            assert.ok(!await check(), 'the link still lacks the grant')
            writeState({ ...demo, dom: [start] })
            assert.ok(!await check(), 'the session bar has not appeared')
            writeState({ ...demo, dom: [start, { ...bar, children: [{ ...bar.children[0], text: 'Take Control' }] }] })
            assert.ok(!await check(), 'a spectator cannot start the tablet')
            assert.equal(readClicks().length, 0)
            writeState(demo)
            waitedForGrant = true
        }
        return strictUntil(label, check)
    })
    assert.ok(waitedForGrant)
    assert.equal(readClicks().length, 1)
    const demoCalls = readCalls()
    assert.ok(demoCalls.some(args => args.includes('find') && args.includes('Open Fake iPad on Demo') && args.includes('--exact')))
    assert.ok(demoCalls.some(args => args.includes('find') && args.includes('End Session')))

    // A hit on a child of Start counts. Neither an overlay nor a moving
    // button should receive the one click, even with the right session.
    for (const dom of [
        [{ ...start, covered: true }, bar],
        [{ ...start, moving: true }, bar],
        [start, start, bar],
    ]) {
        resetLogs()
        writeState({ ...demo, dom })
        await assert.rejects(bootDemo())
        assert.equal(readClicks().length, 0)
    }

    resetLogs()
    writeState({ ...demo, hrefSequence: [other] })
    await assert.rejects(bootDemo(), /session before Start/)
    assert.equal(readClicks().length, 0)

    // The initial hold is real even if Start is missed or the host refuses it.
    const toast = { tag: 'div', attrs: { id: 'toast' }, text: 'Fake iPad did not start. private reason' }
    for (const [state, reason] of [
        [{ miss: true, afterStart: [bar, canvas] }, '"clicked":false'],
        [{ afterStart: [start, bar, toast] }, '"refused":true'],
    ]) {
        resetLogs()
        writeState({ ...demo, ...state })
        await assert.rejects(bootDemo(), error => {
            assert.doesNotMatch(error.message, /private reason|device=|session=/)
            return error.message.includes(reason) && error.message.includes('"sameSession":true')
        })
        assert.equal(readClicks().length, 1)
        assert.ok(!readCalls().some(args => args.includes('reload') || args.includes('End Session')))
    }

    // Never end a different session, even on the same tablet.
    for (const hrefSequence of [
        [assigned, other], [assigned, tablet],
        [assigned, assigned, other], [assigned, assigned, tablet],
        [assigned, assigned, assigned.replace('FAKE-IPAD', 'FAKE-IPHONE')],
    ]) {
        resetLogs()
        writeState({ ...demo, hrefSequence })
        await assert.rejects(bootDemo(), error => {
            assert.ok(!error.message.includes(BROWSER_SESSION) && !error.message.includes(OTHER_BROWSER_SESSION))
            return /demo tablet session|unexpected browser boot device/.test(error.message)
        })
        assert.equal(readClicks().length, 1)
        assert.ok(!readCalls().some(args => args.includes('End Session')))
    }

    // Wait for a usable button and reject wrong or ambiguous links before Start.
    for (const [href, width] of [[assigned, 0], [assigned.replace('FAKE-IPAD', 'other'), 80],
        [`${assigned}&session=${OTHER_BROWSER_SESSION}`, 80]]) {
        resetLogs()
        writeState({
            href,
            dom: [{ ...start, offsetWidth: width }, bar],
        })
        await assert.rejects(checkBrowserBoot({
            origin: ORIGIN, invite: 'synthetic-invite', until: strictUntil,
        }))
        assert.equal(readClicks().length, 0)
    }

    resetLogs()
    writeState({
        href: assigned,
        bodyText: 'private page',
        dom: [start, bar],
    })
    await assert.rejects(checkBrowserBoot({
        origin: ORIGIN, invite: 'synthetic-invite', until: strictUntil,
    }), error => {
        assert.doesNotMatch(error.message, /private page|device=|session=/)
        return error.message.includes('"session":true') && error.message.includes('"canvas":false')
            && error.message.includes('"clicked":true') && error.message.includes('"refused":false')
            && error.message.includes('"heldWithMarker":null')
    })
    assert.equal(readClicks().length, 1)
    assert.ok(!readCalls().some(args => args.includes('reload') || args.includes('End Session')))

    // 6. Disabled Open controls (native disabled, aria-disabled="true", <fieldset disabled>, disabled fallback)
    //    never click and fail closed even if a caller's until does not throw on undefined.
    const disabledDomCases = [
        [reactOpenNode({ disabled: true })],
        [reactOpenNode({ ariaDisabled: true })],
        [reactOpenNode({ inDisabledFieldset: true })],
        [fallbackOpenNode({ disabled: true })],
    ]
    for (const dom of disabledDomCases) {
        resetLogs()
        writeState({
            memberId: MEMBER_ID,
            href: `${ORIGIN}/`,
            clickHref: `${ORIGIN}/h/${HOST_ID}/?device=${encodeURIComponent(AVD)}&session=${BROWSER_SESSION}`,
            dom,
        })
        await assert.rejects(
            checkBrowserBoot({
                origin: ORIGIN,
                invite: 'synthetic-invite',
                liveName: AVD,
                hostId: HOST_ID,
                deviceId: AVD,
                until: strictUntil,
                interrupt: async () => { throw new Error('must not interrupt') },
            }),
            /Timed out waiting for target open control/,
        )
        assert.equal(readClicks().length, 0)

        await assert.rejects(
            checkBrowserBoot({
                origin: ORIGIN,
                invite: 'synthetic-invite',
                liveName: AVD,
                hostId: HOST_ID,
                deviceId: AVD,
                until: async (_label, fn) => fn(),
                interrupt: async () => { throw new Error('must not interrupt') },
            }),
            /missing browser boot target/,
        )
        assert.equal(readClicks().length, 0)
    }

    // 7. Wrong host, wrong device, and same-name decoys alone never satisfy Open control.
    resetLogs()
    writeState({
        memberId: MEMBER_ID,
        href: `${ORIGIN}/`,
        dom: [
            reactOpenNode({ hostId: OTHER_HOST_ID, deviceId: AVD, name: AVD }),
            reactOpenNode({ hostId: HOST_ID, deviceId: 'emulator-5600', name: AVD }),
            reactOpenNode({ hostId: HOST_ID, deviceId: AVD, listKey: `device:${HOST_ID}:${AVD}`, name: AVD }),
            reactOpenNode({ hostId: HOST_ID, deviceId: AVD, listItem: 'other', name: AVD }),
            fallbackOpenNode({ hostId: OTHER_HOST_ID, deviceId: AVD }),
            fallbackOpenNode({ hostId: HOST_ID, deviceId: 'emulator-5600' }),
        ],
    })
    await assert.rejects(
        checkBrowserBoot({
            origin: ORIGIN,
            invite: 'synthetic-invite',
            liveName: AVD,
            hostId: HOST_ID,
            deviceId: AVD,
            until: strictUntil,
            interrupt: async () => { throw new Error('must not interrupt') },
        }),
        /Timed out waiting for target open control/,
    )
    assert.equal(readClicks().length, 0)

    // 8. Origin mismatch during Open control wait rejects immediately without clicking.
    resetLogs()
    writeState({
        memberId: MEMBER_ID,
        href: `${ORIGIN}/`,
        fillHref: 'http://127.0.0.1:49999/',
        dom: [reactOpenNode({ hostId: HOST_ID, deviceId: AVD })],
    })
    await assert.rejects(
        checkBrowserBoot({
            origin: ORIGIN,
            invite: 'synthetic-invite',
            liveName: AVD,
            hostId: HOST_ID,
            deviceId: AVD,
            until: strictUntil,
            interrupt: async () => { throw new Error('must not interrupt') },
        }),
        /unexpected browser boot host/,
    )
    assert.equal(readClicks().length, 0)

    // 9. Duplicates within React, within fallback, and across React + fallback renderers fail as ambiguous.
    const ambiguousDomCases = [
        [reactOpenNode(), reactOpenNode()],
        [reactOpenNode(), reactOpenNode({ disabled: true })],
        [fallbackOpenNode(), fallbackOpenNode()],
        [reactOpenNode(), fallbackOpenNode()],
        [reactOpenNode(), fallbackOpenNode({ disabled: true })],
        [reactOpenNode({ ariaDisabled: true }), fallbackOpenNode()],
    ]
    for (const dom of ambiguousDomCases) {
        resetLogs()
        writeState({
            memberId: MEMBER_ID,
            href: `${ORIGIN}/`,
            clickHref: `${ORIGIN}/h/${HOST_ID}/?device=${encodeURIComponent(AVD)}&session=${BROWSER_SESSION}`,
            dom,
        })
        await assert.rejects(
            checkBrowserBoot({
                origin: ORIGIN,
                invite: 'synthetic-invite',
                liveName: AVD,
                hostId: HOST_ID,
                deviceId: AVD,
                until: strictUntil,
                interrupt: async () => { throw new Error('must not interrupt') },
            }),
            /ambiguous browser boot target/,
        )
        assert.equal(readClicks().length, 0)
    }

    // 10. Duplicate session parameters fail even with the right host, device, member and session value.
    writeState({
        memberId: MEMBER_ID,
        href: `${ORIGIN}/`,
        clickHref: `${ORIGIN}/h/${HOST_ID}/?device=${encodeURIComponent(AVD)}&session=${BROWSER_SESSION}&session=${BROWSER_SESSION}`,
        dom: [reactOpenNode({ hostId: HOST_ID, deviceId: AVD }), startButtonNode(AVD)],
    })
    await assert.rejects(
        checkBrowserBoot({
            origin: ORIGIN,
            invite: 'synthetic-invite',
            liveName: AVD,
            hostId: HOST_ID,
            deviceId: AVD,
            until: strictUntil,
            interrupt: async () => { throw new Error('must not interrupt') },
        }),
        /ambiguous browser boot session/,
    )

    // 11. Duplicate device parameters fail even with the right member and session.
    writeState({
        memberId: MEMBER_ID,
        href: `${ORIGIN}/`,
        clickHref: `${ORIGIN}/h/${HOST_ID}/?device=${encodeURIComponent(AVD)}&device=${encodeURIComponent(AVD)}&session=${BROWSER_SESSION}`,
        dom: [reactOpenNode({ hostId: HOST_ID, deviceId: AVD }), startButtonNode(AVD)],
    })
    await assert.rejects(
        checkBrowserBoot({
            origin: ORIGIN,
            invite: 'synthetic-invite',
            liveName: AVD,
            hostId: HOST_ID,
            deviceId: AVD,
            until: strictUntil,
            interrupt: async () => { throw new Error('must not interrupt') },
        }),
        /unexpected browser boot device/,
    )

    // 12. Same-name substitution to a different host fails before Start.
    writeState({
        memberId: MEMBER_ID,
        href: `${ORIGIN}/`,
        clickHref: `${ORIGIN}/h/${OTHER_HOST_ID}/?device=${encodeURIComponent(AVD)}&session=${BROWSER_SESSION}`,
        dom: [reactOpenNode({ hostId: HOST_ID, deviceId: AVD }), startButtonNode(AVD)],
    })
    await assert.rejects(
        checkBrowserBoot({
            origin: ORIGIN,
            invite: 'synthetic-invite',
            liveName: AVD,
            hostId: HOST_ID,
            deviceId: AVD,
            until: strictUntil,
            interrupt: async () => { throw new Error('must not interrupt') },
        }),
        /unexpected browser boot host/,
    )

    // 13. Route drift after member_id fetch fails before clicking Start.
    writeState({
        memberId: MEMBER_ID,
        href: `${ORIGIN}/`,
        clickHref: `${ORIGIN}/h/${HOST_ID}/?device=${encodeURIComponent(AVD)}`,
        hrefSequence: [
            `${ORIGIN}/h/${HOST_ID}/?device=${encodeURIComponent(AVD)}`,
            `${ORIGIN}/h/${OTHER_HOST_ID}/?device=${encodeURIComponent(AVD)}`,
        ],
        dom: [reactOpenNode({ hostId: HOST_ID, deviceId: AVD }), startButtonNode(AVD)],
    })
    await assert.rejects(
        checkBrowserBoot({
            origin: ORIGIN,
            invite: 'synthetic-invite',
            liveName: AVD,
            hostId: HOST_ID,
            deviceId: AVD,
            until: strictUntil,
            interrupt: async () => { throw new Error('must not interrupt') },
        }),
        /unexpected browser boot host/,
    )

    // 14. Duplicate session param appearing on readSessionId during interrupt rejects immediately.
    writeState({
        memberId: MEMBER_ID,
        href: `${ORIGIN}/`,
        clickHref: `${ORIGIN}/h/${HOST_ID}/?device=${encodeURIComponent(AVD)}`,
        startHref: `${ORIGIN}/h/${HOST_ID}/?device=${encodeURIComponent(AVD)}&session=${BROWSER_SESSION}&session=${OTHER_BROWSER_SESSION}`,
        hrefSequence: [
            `${ORIGIN}/h/${HOST_ID}/?device=${encodeURIComponent(AVD)}`,
            `${ORIGIN}/h/${HOST_ID}/?device=${encodeURIComponent(AVD)}`,
            `${ORIGIN}/h/${HOST_ID}/?device=${encodeURIComponent(AVD)}&session=${BROWSER_SESSION}`,
        ],
        dom: [reactOpenNode({ hostId: HOST_ID, deviceId: AVD }), startButtonNode(AVD)],
    })
    await assert.rejects(
        checkBrowserBoot({
            origin: ORIGIN,
            invite: 'synthetic-invite',
            liveName: AVD,
            hostId: HOST_ID,
            deviceId: AVD,
            until: strictUntil,
            interrupt: async session => { session.readSessionId() },
        }),
        /ambiguous browser boot session/,
    )

    // 15. Missing hostId/deviceId fails closed when interrupt is requested.
    await assert.rejects(
        checkBrowserBoot({
            origin: ORIGIN,
            invite: 'synthetic-invite',
            liveName: AVD,
            until: strictUntil,
            interrupt: async () => {},
        }),
        /missing browser boot target/,
    )
})

test('assertHeldBrowserSession rejects same-name substitution and enforces iOS UDID hold while preserving timing', () => {
    const avdKey = fleetDeviceSessionId(HOST_ID, AVD)
    const simKey = fleetDeviceSessionId(HOST_ID, SIM_UDID)

    // Same-name substitution on same host (emulator-5600 carrying AVD as originalName) is rejected.
    const sameNameHosts = [makeHost(HOST_ID, HOST_NAME, [
        { id: 'emulator-5600', name: AVD, originalName: AVD, state: 'booting', session: heldSession() },
    ])]
    assert.throws(
        () => assertHeldBrowserSession(sameNameHosts, {
            hostId: HOST_ID, host: HOST_NAME, deviceId: AVD, inventorySessionId: avdKey,
            sessionId: BROWSER_SESSION, memberId: MEMBER_ID,
        }),
        /missing boot session/,
    )

    // Same-name substitution on another host with identical display name is rejected.
    const otherHost = [makeHost(OTHER_HOST_ID, HOST_NAME, [
        { id: AVD, name: AVD, state: 'booting', session: heldSession() },
    ])]
    assert.throws(
        () => assertHeldBrowserSession(otherHost, {
            hostId: HOST_ID, host: HOST_NAME, deviceId: AVD, inventorySessionId: avdKey,
            sessionId: BROWSER_SESSION, memberId: MEMBER_ID,
        }),
        /missing boot session/,
    )

    // Wrong inventory key is rejected.
    assert.throws(
        () => assertHeldBrowserSession(
            [makeHost(HOST_ID, HOST_NAME, [{ id: AVD, name: AVD, state: 'booting', session: heldSession() }])],
            {
                hostId: HOST_ID, host: HOST_NAME, deviceId: AVD, inventorySessionId: simKey,
                sessionId: BROWSER_SESSION, memberId: MEMBER_ID,
            },
        ),
        /boot target mismatch/,
    )

    // iOS simulator UDID: allows booted hub state when allowBooted is true (native timing check guards completion).
    const simHosts = state => [makeHost(HOST_ID, HOST_NAME, [
        { id: OTHER_SIM_UDID, name: SIM_NAME, state: 'booting', session: heldSession() },
        { id: SIM_UDID, name: 'Renamed Sim', originalName: SIM_NAME, state, session: heldSession() },
    ])]
    assert.equal(assertHeldBrowserSession(simHosts('booting'), {
        hostId: HOST_ID, host: HOST_NAME, deviceId: SIM_UDID, inventorySessionId: simKey,
        sessionId: BROWSER_SESSION, memberId: MEMBER_ID, allowBooted: true,
    }), true)
    assert.equal(assertHeldBrowserSession(simHosts('booted'), {
        hostId: HOST_ID, host: HOST_NAME, deviceId: SIM_UDID, inventorySessionId: simKey,
        sessionId: BROWSER_SESSION, memberId: MEMBER_ID, allowBooted: true,
    }), true)
    // Android (default allowBooted=false) still rejects booted.
    assert.throws(
        () => assertHeldBrowserSession(simHosts('booted'), {
            hostId: HOST_ID, host: HOST_NAME, deviceId: SIM_UDID, inventorySessionId: simKey,
            sessionId: BROWSER_SESSION, memberId: MEMBER_ID,
        }),
        /missed emulator boot window/,
    )
    // iOS rejects free, waiting, replaced, wrong-member, agent and local holds even on booted simulator.
    const badSessions = [
        null,
        heldSession({ state: 'waiting' }),
        heldSession({ id: OTHER_BROWSER_SESSION }),
        heldSession({ member: { id: OTHER_MEMBER_ID, name: 'Other' } }),
        heldSession({ holder: 'agent' }),
        heldSession({ holder: 'local' }),
    ]
    for (const session of badSessions) {
        assert.throws(() => assertHeldBrowserSession(
            [makeHost(HOST_ID, HOST_NAME, [{ id: SIM_UDID, name: SIM_NAME, state: 'booted', session }])],
            {
                hostId: HOST_ID, host: HOST_NAME, deviceId: SIM_UDID, inventorySessionId: simKey,
                sessionId: BROWSER_SESSION, memberId: MEMBER_ID, allowBooted: true,
            },
        ))
    }
    // Preserved native simulator timing check: Booted at interface passes, Booted after ready fails.
    const daemon = stages => ({
        output: stages.map(stage => JSON.stringify({ event: 'simulator_boot', stage }) + '\n').join(''),
    })
    assert.equal(simulatorBootWindow('Booted', ['starting', 'state', 'bootstatus', 'display', 'interface']), 'Booted, Mac at interface')
    assert.equal(bootStageCount(daemon(['starting', 'state'])), 2)
    assert.throws(() => simulatorBootWindow('Booted', ['starting', 'interface', 'ready']), /missed simulator boot window/)
})

test('verifyQuarantine rechecks Android child and announcement synchronously after final async checks and before SIGKILL', async t => {
    const sandbox = makeSandbox(t)
    const invKey = fleetDeviceSessionId(HOST_ID, AVD)
    const announcementPath = writeAnnouncement(sandbox.homeRunning, PID)
    const receipt = {
        schema: ANDROID_BOOT_LOSS_RECEIPT_SCHEMA,
        kind: ANDROID_BOOT_LOSS_RECEIPT_KIND,
        avd: AVD,
        pid: PID,
        daemonPid: DAEMON_PID,
        phase: 'booting',
        announcementFile: `pid_${PID}.ini`,
        announcementDir: sandbox.homeRunning,
        observedAt: '2026-12-21T00:00:00.000Z',
    }
    const baseOpts = (marker, { daemonPid = DAEMON_PID, checkHeld, recheckBeforeKill, checkRow, progress = () => {}, onKill = () => {} } = {}) => ({
        start: () => ({
            done: Promise.resolve(),
            exitCode: 1,
            output: JSON.stringify({ ok: false, common: [{ id: 'shared_cleanup', status: 'fail' }] }),
            errors: '',
        }),
        daemon: { pid: daemonPid, kill: () => { onKill(); return true }, done: Promise.resolve(), signalCode: 'SIGKILL' },
        marker,
        pending: { sessionId: invKey, revision: 'first' },
        challenger: { call: async () => 'already in use' },
        inventoryRows: async () => [],
        restart: () => ({}),
        until: async (_l, fn) => fn(),
        progress,
        boot: {
            android: true,
            requireReceipt: true,
            expectedAvd: AVD,
            receipt,
            env: sandbox.env,
            checkRow,
            checkHeld,
            recheckBeforeKill,
        },
    })

    // 1. Child exits during final async boot.checkHeld() -> refused before SIGKILL.
    {
        const marker = join(sandbox.root, 'm1', 'FleetShutdown', createHash('sha256').update(AVD).digest('hex'))
        mkdirSync(marker, { recursive: true, mode: 0o700 })
        let childPid = PID
        let killed = false
        await assert.rejects(
            verifyQuarantine(baseOpts(marker, {
                checkHeld: async () => { childPid = undefined },
                recheckBeforeKill: () => assertFreshAndroidBoot({
                    daemon: { pid: DAEMON_PID },
                    pid: PID,
                    avd: AVD,
                    announcementDir: sandbox.homeRunning,
                    env: sandbox.env,
                    resolveGuestPID: () => childPid,
                }),
                onKill: () => { killed = true },
            })),
            /emulator child exited or changed before interruption/,
        )
        assert.equal(killed, false)
    }

    // 2. Child PID changes during final async read -> refused before SIGKILL.
    {
        const marker = join(sandbox.root, 'm2', 'FleetShutdown', createHash('sha256').update(AVD).digest('hex'))
        mkdirSync(marker, { recursive: true, mode: 0o700 })
        let childPid = PID
        let killed = false
        await assert.rejects(
            verifyQuarantine(baseOpts(marker, {
                checkHeld: async () => { childPid = OTHER_PID },
                recheckBeforeKill: () => assertFreshAndroidBoot({
                    daemon: { pid: DAEMON_PID },
                    pid: PID,
                    avd: AVD,
                    announcementDir: sandbox.homeRunning,
                    env: sandbox.env,
                    resolveGuestPID: () => childPid,
                }),
                onKill: () => { killed = true },
            })),
            /emulator child exited or changed before interruption/,
        )
        assert.equal(killed, false)
    }

    // 3. Announcement disappears during final async read -> refused before SIGKILL.
    {
        const marker = join(sandbox.root, 'm3', 'FleetShutdown', createHash('sha256').update(AVD).digest('hex'))
        mkdirSync(marker, { recursive: true, mode: 0o700 })
        let killed = false
        await assert.rejects(
            verifyQuarantine(baseOpts(marker, {
                checkHeld: async () => { rmSync(announcementPath) },
                recheckBeforeKill: () => assertFreshAndroidBoot({
                    daemon: { pid: DAEMON_PID },
                    pid: PID,
                    avd: AVD,
                    announcementDir: sandbox.homeRunning,
                    env: sandbox.env,
                    resolveGuestPID: () => PID,
                }),
                onKill: () => { killed = true },
            })),
            /emulator announcement missing or changed before interruption/,
        )
        assert.equal(killed, false)
    }

    // Restore announcement for remaining cases.
    writeAnnouncement(sandbox.homeRunning, PID)

    // 4. Announcement moves to another discovery directory -> refused before SIGKILL.
    {
        const marker = join(sandbox.root, 'm4', 'FleetShutdown', createHash('sha256').update(AVD).digest('hex'))
        mkdirSync(marker, { recursive: true, mode: 0o700 })
        const moved = writeAnnouncement(sandbox.tmpRunning, PID)
        rmSync(announcementPath)
        let killed = false
        await assert.rejects(
            verifyQuarantine(baseOpts(marker, {
                checkHeld: async () => {},
                recheckBeforeKill: () => assertFreshAndroidBoot({
                    daemon: { pid: DAEMON_PID },
                    pid: PID,
                    avd: AVD,
                    announcementDir: sandbox.homeRunning,
                    env: sandbox.env,
                    resolveGuestPID: () => PID,
                }),
                onKill: () => { killed = true },
            })),
            /emulator announcement missing or changed before interruption/,
        )
        assert.equal(killed, false)
        rmSync(moved)
        writeAnnouncement(sandbox.homeRunning, PID)
    }

    // 5. Missing recheckBeforeKill or async recheckBeforeKill -> refused before SIGKILL.
    {
        const marker = join(sandbox.root, 'm5', 'FleetShutdown', createHash('sha256').update(AVD).digest('hex'))
        mkdirSync(marker, { recursive: true, mode: 0o700 })
        let killed = false
        await assert.rejects(
            verifyQuarantine(baseOpts(marker, { onKill: () => { killed = true } })),
            /missing pre-kill android boot check/,
        )
        assert.equal(killed, false)
        await assert.rejects(
            verifyQuarantine(baseOpts(marker, {
                recheckBeforeKill: async () => {},
                onKill: () => { killed = true },
            })),
            /pre-kill boot check must be synchronous/,
        )
        assert.equal(killed, false)
    }

    // 6. Observed completion during final check is rejected.
    {
        const marker = join(sandbox.root, 'm6', 'FleetShutdown', createHash('sha256').update(AVD).digest('hex'))
        mkdirSync(marker, { recursive: true, mode: 0o700 })
        await assert.rejects(
            verifyQuarantine(baseOpts(marker, {
                checkHeld: async () => {},
                recheckBeforeKill: () => assertFreshAndroidBoot({
                    daemon: { pid: DAEMON_PID },
                    pid: PID,
                    avd: AVD,
                    announcementDir: sandbox.homeRunning,
                    env: sandbox.env,
                    resolveGuestPID: () => PID,
                }),
                checkRow: async () => ({ state: 'booted' }),
            })),
            /emulator boot finished before the interruption/,
        )
    }

    // 7. Exact call order and qualified progress message when row is withdrawn after kill.
    {
        const marker = join(sandbox.root, 'm7', 'FleetShutdown', createHash('sha256').update(AVD).digest('hex'))
        mkdirSync(marker, { recursive: true, mode: 0o700 })
        const order = []
        const messages = []
        let restarted = false
        await verifyQuarantine({
            ...baseOpts(marker, {
                checkHeld: async () => { order.push('checkHeld') },
                recheckBeforeKill: () => {
                    order.push('recheckBeforeKill')
                    assertFreshAndroidBoot({
                        daemon: { pid: DAEMON_PID },
                        pid: PID,
                        avd: AVD,
                        announcementDir: sandbox.homeRunning,
                        env: sandbox.env,
                        resolveGuestPID: () => PID,
                    })
                },
                onKill: () => { order.push('kill') },
                checkRow: async () => { order.push('confirmRow'); return undefined },
                progress: message => messages.push(message),
            }),
            inventoryRows: async () => restarted
                ? [{ sessionId: invKey, revision: 'second', state: 'unavailable', busy: false }]
                : [],
            restart: () => { restarted = true; return {} },
        })
        assert.deepEqual(order, ['checkHeld', 'recheckBeforeKill', 'kill', 'confirmRow'])
        assert.ok(messages.some(m => m.includes('last observed hub state (withdrawn); native boot completion is not directly reported by Android')))
    }
})

test('test-flow-fleet.mjs wires exact pinning, iOS hold check, pre-kill Android recheck and qualified wording', () => {
    const fleetScript = readFileSync(resolve('Scripts/test-flow-fleet.mjs'), 'utf8')
    assert.match(fleetScript, /resolvePinnedBootTarget\(/)
    assert.match(fleetScript, /hostId:\s*pinned\.hostId/)
    assert.match(fleetScript, /deviceId:\s*pinned\.deviceId/)
    assert.match(fleetScript, /if \(browserBootLoss\) \{\s*assert\.ok\(pinned && browserSession/)
    assert.match(fleetScript, /allowBooted:\s*!android/)
    assert.match(fleetScript, /boot\.recheckBeforeKill\s*=\s*\(\)\s*=>\s*assertFreshAndroidBoot\(/)
    assert.match(fleetScript, /native Android boot completion is not directly reported/)
    // Legacy non-receipt Android confirmBootInterrupted control remains valid.
    return confirmBootInterrupted({ android: true, daemon: { pid: DAEMON_PID, output: '' } })
})
