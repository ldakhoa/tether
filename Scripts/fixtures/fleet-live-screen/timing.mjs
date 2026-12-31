import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { compare } from './screen.mjs'

// A fallback can still produce perfectly good pictures. It cannot supply
// the missing side of a JPEG versus H.264 comparison.
export function checkCodec(query, { hello, pictures }) {
    const expected = new URLSearchParams(query).get('codec') ?? 'h264'
    assert.equal(hello.codec, expected, 'the stream chose a different codec')
    assert.ok(pictures.length > 0 && pictures.every(picture => picture.codec === expected),
        'expected pictures with the requested codec')
}

export function checkDisplay(profile, display, gpu) {
    assert.equal(gpu, 'lavapipe', 'Timed scrolls require the lavapipe renderer')
    if (profile === 'phone-live') {
        assert.match(display, /Physical size: 648x1404\b/)
        assert.match(display, /Physical density: 264\b/)
    } else if (profile === 'phone') {
        assert.match(display, /Physical size: 1080x2340\b/)
        assert.match(display, /Physical density: 440\b/)
    }
    assert.doesNotMatch(display, /Override (size|density):/)
}

// Times are differences within each clock. Android, the worker and the browser do not
// have to agree about the time of day.
export function intervals(pictures, seconds) {
    const gaps = pictures.slice(1).map((picture, i) => ({
        worker: (picture.micros - pictures[i].micros) / 1000,
        client: picture.at - pictures[i].at,
        skipped: Math.max(0, picture.number - pictures[i].number - 1),
    }))
    const median = field => {
        const values = gaps.map(gap => gap[field]).sort((a, b) => a - b)
        return values.length ? Math.round(values[Math.floor(values.length / 2)]) : null
    }
    return {
        fps: Number((pictures.length / seconds).toFixed(1)),
        workerMs: median('worker'), clientMs: median('client'),
        skipped: gaps.reduce((total, gap) => total + gap.skipped, 0),
    }
}

// Decode after timing, without inventing frames to match a fixed playback rate.
export function decodeMotion({ query, hello, pictures }, from, swipes, width, height) {
    // The decoder only sees bytes. A late codec mismatch can still decode successfully.
    checkCodec(query, { hello, pictures })
    const index = pictures.slice(0, from).findLastIndex(one => one.key || one.codec === 'jpeg')
    assert.ok(index >= 0, 'no preceding key picture for the scroll')
    const data = pictures.slice(index)
    const input = Buffer.concat(data.map(one => one.data))
    const decoding = performance.now()
    const grey = execFileSync('ffmpeg', ['-v', 'error', '-f', data[0].codec === 'jpeg' ? 'mjpeg' : 'h264',
        '-i', '-', '-vf', `scale=${width}:${height},format=gray`, '-fps_mode', 'passthrough', '-f', 'rawvideo', '-'],
        { input, maxBuffer: 1 << 27 })
    const offlineDecodeMs = Math.round(performance.now() - decoding)
    return { ...motion(grey, width * height, data, from - index, swipes), offlineDecodeMs }
}

// Count visible changes against the previous decoded frame, including the still
// picture just before the first swipe. H.264 can repeat it to keep the stream alive.
export function motion(grey, size, pictures, from, swipes) {
    if (from < 1 || from > pictures.length || grey.length !== pictures.length * size) {
        throw new Error('Expected one decoded frame per picture and a preceding still')
    }
    const frame = n => grey.subarray(n * size, (n + 1) * size)
    const changes = []
    for (let n = from; n < pictures.length; n++) {
        if (compare(frame(n - 1), frame(n)).apart > 0.5) changes.push(pictures[n])
    }
    const during = pictures.slice(from)
    // A change after a swipe began can still be part of an earlier animation.
    // Never borrow a change from the next swipe when this one has none.
    const samples = swipes.map(({ started, moveSent, ended }, index) => {
        assert.ok(!index || started >= swipes[index - 1].ended, 'swipe windows must not overlap')
        assert.ok(Number.isFinite(moveSent) && moveSent >= started && moveSent < ended,
            'expected the first move within its swipe')
        const within = picture => picture.at >= started && picture.at < ended
        const first = during.find(within)
        const changed = changes.find(within)
        // A change and the first move can round to the same millisecond.
        // Keep their order and look for a later change even if one arrived early.
        const fromMove = changes.find(picture => picture.at >= moveSent && picture.at < ended)
        return {
            picture: first ? Math.round(first.at - started) : null,
            change: changed ? Math.round(changed.at - started) : null,
            beforeMove: changed ? changed.at < moveSent : null,
            fromMove: fromMove ? Math.round(fromMove.at - moveSent) : null,
            // The worker clock starts with the stream. Compare these same two
            // pictures on that clock, without subtracting the client's start.
            worker: changed ? Math.round((changed.micros - first.micros) / 1000) : null,
        }
    })
    return {
        changed: changes.length,
        nextPictureMs: samples.map(one => one.picture),
        nextChangeMs: samples.map(one => one.change),
        changeBeforeMove: samples.map(one => one.beforeMove),
        moveToChangeMs: samples.map(one => one.fromMove),
        workerPictureToChangeMs: samples.map(one => one.worker),
    }
}

export function scrollReport({ sample, codec, profile, gpu, seconds, emulatorCpu, stats, pictures, swipes, visible }) {
    const reading = pattern => {
        const value = stats.match(pattern)?.[1]
        return value === undefined ? null : Number(value)
    }
    return {
        sample, codec, profile, gpu, seconds: +seconds.toFixed(2),
        appFrames: reading(/Total frames rendered:\s*(\d+)/),
        appP50Ms: reading(/50th percentile:\s*(\d+)ms/),
        appP90Ms: reading(/90th percentile:\s*(\d+)ms/),
        beginAcceptedMs: swipes.map(one => Math.round(one.begin - one.started)),
        firstMoveSentMs: swipes.map(one => Math.round(one.moveSent - one.started)),
        firstMoveAcceptedMs: swipes.map(one => Math.round(one.move - one.started)),
        pictures: pictures.length, ...intervals(pictures, seconds), ...visible,
        changedFps: +(visible.changed / seconds).toFixed(1), emulatorCpu: +emulatorCpu.toFixed(2),
    }
}

export function describeChanges({ sample, nextChangeMs: [first, ...later] }) {
    const time = ms => ms === null ? 'no change' : `${ms} ms`
    return `${sample} time to a changed picture, first swipe ${time(first)}, later swipes ${later.map(time).join(', ')}`
}
