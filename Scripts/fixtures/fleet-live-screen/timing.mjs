import { compare } from './screen.mjs'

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

// Count visible changes against the previous decoded frame, including the still
// picture just before the first swipe. H.264 can repeat it to keep the stream alive.
export function motion(grey, size, pictures, from, swipes) {
    if (from < 1 || from > pictures.length || grey.length !== pictures.length * size) {
        throw new Error('Expected one decoded frame per picture and a preceding still')
    }
    const frame = n => grey.subarray(n * size, (n + 1) * size)
    const changes = []
    for (let n = from; n < pictures.length; n++) {
        if (compare(frame(n - 1), frame(n)).apart > 0.5) changes.push(pictures[n].at)
    }
    return {
        changed: changes.length,
        // A change after the swipe began can still be part of an earlier animation.
        nextChangeMs: swipes.map(({ started, ended }) => {
            const next = changes.find(at => at >= started && at < ended)
            return next === undefined ? null : Math.round(next - started)
        }),
    }
}
