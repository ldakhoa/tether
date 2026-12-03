import os

/// Timestamps for the steps from a pairing link or code to the first picture, in the unified log
/// (`log stream --predicate 'subsystem == "dev.tether.ios"'`). Kept so a slow step on a phone can be
/// timed without a debugger; nothing is logged that names a person or a device.
let flowLog = Logger(subsystem: "dev.tether.ios", category: "flow")
