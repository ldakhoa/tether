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

export function rendered(output) {
    const match = output.match(/Total frames rendered:\s*(\d+)/)
    return match ? Number(match[1]) : null
}
