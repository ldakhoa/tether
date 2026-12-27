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

// Android's per-frame timestamps are nanoseconds on the device. The stages overlap.
export function rendering(output) {
    const lines = output.split(/\r?\n/).map(line => line.trim())
    const first = lines.findIndex(line => line.startsWith('Flags,') && line.includes(',IntendedVsync,'))
    if (first < 0) return {}
    const columns = lines[first].split(',')
    const rows = lines.slice(first + 1).filter(line => line.startsWith('0,')).map(line => line.split(',').map(Number))
    const median = (from, to) => {
        const values = rows.map(row => (row[columns.indexOf(to)] - row[columns.indexOf(from)]) / 1e6)
            .filter(n => n >= 0 && n < 10000).sort((a, b) => a - b)
        return values.length ? Math.round(values[Math.floor(values.length / 2)]) : null
    }
    return {
        drawMs: median('DrawStart', 'SyncQueued'), syncMs: median('SyncQueued', 'SyncStart'),
        issueMs: median('SyncStart', 'SwapBuffers'), swapMs: median('SwapBuffers', 'SwapBuffersCompleted'),
        gpuMs: median('IssueDrawCommandsStart', 'GpuCompleted'),
        totalMs: median('IntendedVsync', 'FrameCompleted'),
    }
}
