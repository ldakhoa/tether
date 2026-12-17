#import "TetherSimulatorBridge.h"

#import <fcntl.h>
#import <time.h>

// The stages of a simulator read, in the file and the format of tether-core's trace.rs.

static int TSBTraceFile(void) {
    static int file = -1;
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        const char *path = getenv("TETHER_TRACE_FILE");
        if (path && *path) file = open(path, O_WRONLY | O_APPEND | O_CREAT | O_CLOEXEC, 0644);
    });
    return file;
}

uint64_t TSBTraceBegin(void) {
    return TSBTraceFile() < 0 ? 0 : clock_gettime_nsec_np(CLOCK_UPTIME_RAW);
}

void TSBTraceEnd(const char *stage, uint64_t begun) {
    if (begun == 0) return;
    char line[200];
    int length = snprintf(line, sizeof line, "{\"stage\":\"%s\",\"start_ns\":%llu,\"end_ns\":%llu,\"detail\":{}}\n", stage, begun, clock_gettime_nsec_np(CLOCK_UPTIME_RAW));
    // One write per line: the Rust side appends to the same file.
    if (length > 0 && length < (int)sizeof line) (void)write(TSBTraceFile(), line, (size_t)length);
}
