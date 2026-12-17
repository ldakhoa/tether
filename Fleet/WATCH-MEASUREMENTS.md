# Local Fleet Watch measurements, 15 December 2026

Harness bb38756c with 5cb00910 binaries, debug standalone CLI, daemon
and Fleet CLI. One Apple M5 Pro Mac, 24 GiB RAM, macOS 27.2.1 (26B131),
Xcode 27.2, Node 26.8.1, AC power. Other workloads shared the host.
macOS reported no recorded thermal warning. Memory pressure reached
warning between runs and the iOS harness waited before starting. Thermal
state and CPU load during individual samples were not captured.

Run from the Fleet checkout with the runtimes installed.

```sh
make standalone-cli fleet-cli DEBUG=1 JOBS=4
TETHER_FRAME_SAMPLES=10 FLOW_ANDROID_API=35 JOBS=4 bash Scripts/test-flow-live.sh android-frame
TETHER_FRAME_SAMPLES=10 FLOW_IOS=26-3 JOBS=4 bash Scripts/test-flow-live.sh ios-frame
```

Each run uses a new booted test device, loopback HTTP/WS, one authenticated
MCP process and one lease at a time. Audio disabled. No browser, network
shaping or external proxy. The harness accepts 1–20 attempts (default 1).
It checks the same revision is free after each disconnect.

- Grant spans Node's call to connect_device through parsing the successful
  reply including the Watch link. It includes MCP and hub overhead.
- PNG spans that reply to the first binary message on a new Watch connection.
  The test checks PNG signature, dimensions and trailer. Times use
  performance.now() in one process. No decode, rendering or input occurs.
- The first connection is separate from nine repeat claims. All 20 succeeded.
  Nearest-rank percentiles on the nine repeats are descriptive only.
  p95 and p99 both select the maximum. No production threshold is inferred.

| Device | Metric (ms) | First | Repeat p50 | Repeat p95 | Repeat p99 |
| --- | --- | ---: | ---: | ---: | ---: |
| Pixel 5 Android 15 API 35 | Grant | 25.96 | 2.77 | 3.64 | 3.64 |
| Pixel 5 Android 15 API 35 | PNG | 576.07 | 220.86 | 244.74 | 244.74 |
| iPhone 17 iOS 26.3 | Grant | 8.14 | 4.96 | 6.45 | 6.45 |
| iPhone 17 iOS 26.3 | PNG | 2126.10 | 249.46 | 279.44 | 279.44 |

## Raw samples

```csv
platform,attempt,width,height,requestToGrantMs,grantToPngMs
android,1,591,1280,25.96,576.07
android,2,591,1280,3.02,218.12
android,3,591,1280,2.57,214.41
android,4,591,1280,2.77,221.76
android,5,591,1280,3.11,212.3
android,6,591,1280,2.06,222.08
android,7,591,1280,2.99,225.94
android,8,591,1280,1.91,220.86
android,9,591,1280,3.64,214.04
android,10,591,1280,2.37,244.74
ios,1,589,1280,8.14,2126.1
ios,2,589,1280,6,279.44
ios,3,589,1280,6.45,250.13
ios,4,589,1280,5.34,51.09
ios,5,589,1280,4.96,256.44
ios,6,589,1280,4.3,247.9
ios,7,589,1280,4.02,39.59
ios,8,589,1280,4.96,243.74
ios,9,589,1280,4.71,249.46
ios,10,589,1280,4.45,250.94
```

## Optional local reverse proxy check

Use Node 26, OpenSSL 3 and Caddy 2 on PATH with the builds above.
Run one platform at a time. Do not disable TLS verification.

```sh
TETHER_TEST_FLEET_HTTPS=1 FLOW_ANDROID_API=35 JOBS=4 bash Scripts/test-flow-live.sh android-frame
TETHER_TEST_FLEET_HTTPS=1 FLOW_IOS=26-3 JOBS=4 bash Scripts/test-flow-live.sh ios-frame
```

The harness sets up the operator locally, creates an invitation, then
restarts the hub with a public origin on loopback behind Caddy. Only the
Node test process trusts the temporary self-signed IP certificate. No
system trust changes or external DNS are needed. A separate QA account
accepts the invitation and signs in again via HTTPS. The test checks
cookie attributes, issues a device token, requires HTTP 401 without a
session and 403 with a foreign origin at the Watch endpoint, and reads
inventory over HTTPS. These two probes precede the WebSocket upgrade.
The QA session then receives a PNG through authenticated WSS at the
advertised Watch origin. While QA controls the device, the admin’s device
token must receive HTTP 409 from the HTTPS screenshot endpoint. After QA
disconnects, the same request must return HTTP 200 with a PNG and the
inspection must release its hold. The harness discards the image in memory.
These probes run outside the grant and first-frame timings.
The daemon and MCP client still connect directly
over loopback. This does not exercise HTTPS on those Rust clients,
cross-machine networking, browser cookie enforcement or user input.
Keep these timings separate from the direct WS samples above.

## CPU and memory around sequential leases

Local debug binaries at 12b457fd on the Mac above, same toolchain,
AC power, other host workloads including an unrelated emulator.
Run these separately. Each starts a disposable device and keeps the
same hub, daemon and MCP client across three claims on that device.

```sh
node --test Scripts/fixtures/fleet-resources.test.mjs
TETHER_FRAME_SAMPLES=3 TETHER_WATCH_RESOURCES=1 FLOW_ANDROID_API=35 JOBS=4 bash Scripts/test-flow-live.sh android-frame
TETHER_FRAME_SAMPLES=3 TETHER_WATCH_RESOURCES=1 FLOW_IOS=26-3 JOBS=4 bash Scripts/test-flow-live.sh ios-frame
```

Direct loopback WS with audio off. The harness reads Darwin ps for
the three child processes 11 times roughly one second apart. Idle
precedes the first request. Watch starts after the first PNG. Released
starts after disconnect and discovery of the same free device revision.
The next claim follows the released window. CPU is cumulative process
time delta in centiseconds converted to milliseconds, divided by elapsed
milliseconds and multiplied by 100 for percent of one logical core.
Zero may reflect rounding. RSS is resident memory, including shared
pages. Do not sum process RSS to estimate total memory.

[Raw samples](watch-resources-2026-12-15.jsonl) include CPU deltas and
all RSS readings (KiB) by phase. Trial 1 on each platform was a single
lease pilot. Android trial 2 stopped during the second of three planned
leases on 4b59429f. It received a valid initial image but failed a check
for additional images. Only the first lease has complete timings.
There was no iOS trial 2. Both trial 3 runs used the revised harness.
Watch suppresses duplicate images. The harness now requires an open
socket through the window and checks the same session ID and busy
revision at the end. A quiet window cannot distinguish an unchanged
screen from stalled updates.

Trial 3 ran on a Pixel 5 (Android 15, API 35, 591×1280 PNG) and
iPhone 17 (iOS 26.3, 589×1280 PNG). RSS columns give final daemon
samples in MiB. CPU columns give Watch averages per process.

| Platform | Lease | Grant ms | Grant to PNG ms | Extra images | Hub % | Daemon % | MCP % | Watch RSS | Released RSS |
|---|---|---:|---:|---:|---:|---:|---:|---:|---:|
| Android | 1 | 9.03 | 569.24 | 14 | 0.3 | 24.8 | 0.1 | 316.9 | 212.1 |
| Android | 2 | 3.44 | 241.85 | 1 | 0.2 | 18.7 | 0.0 | 164.4 | 150.6 |
| Android | 3 | 2.85 | 240.66 | 0 | 0.2 | 17.3 | 0.0 | 228.5 | 174.9 |
| iOS | 1 | 155.19 | 6597.58 | 2 | 0.4 | 25.3 | 0.0 | 52.9 | 39.7 |
| iOS | 2 | 15.75 | 249.18 | 5 | 0.2 | 20.6 | 0.0 | 53.6 | 55.2 |
| iOS | 3 | 5.44 | 243.16 | 0 | 0.2 | 19.9 | 0.0 | 54.5 | 54.9 |

Nearest-rank p50/p95/p99 for trial 3 only, three samples each. Both
upper ranks are the maximum. These include the first and subsequent
claims and cannot predict production tails.

- Android idle RSS 35.2 MiB, grant 3.44/9.03/9.03 ms, first PNG after grant 241.85/569.24/569.24 ms.
- iOS idle RSS 15.5 MiB, grant 15.75/155.19/155.19 ms, first PNG after grant 249.18/6597.58/6597.58 ms.

Both final trials completed 3/3 with zero cancellations. Darwin memory
pressure sampling started partway through Android trial 3. It recorded
normal and warning levels, including warnings during the iOS test.
No causal attribution for the slower first iOS frame is possible here.
RSS remained above idle at the end of the last released window on
both platforms. These short windows cannot diagnose a leak. Measure
longer idle recovery and repeat with host CPU, device runtime memory,
network conditions and controlled visible changes before setting
capacity or interactive latency budgets.

## Two concurrent Android workers on one Mac

Use the same local builds, with Android SDK and the API 35 Google APIs
arm64 image installed. Run on a dedicated test Mac with room for two
additional headless emulators. The harness checks for normal macOS memory
pressure and 12 GiB free before starting each member of the warm pair.
If macOS reports warning pressure, it waits up to 30 one-second intervals
for normal pressure. Critical or unknown readings stop the test immediately.
These are conservative test conditions. They do not set production
capacity. The run can also start single workers sequentially for idle
expiry and native suite checks.

```sh
TETHER_TEST_TWO_WORKERS=1 TETHER_TEST_FLEET_WORKER=1 TETHER_TEST_FLEET_WARM=1 \
  FLOW_ANDROID_API=35 JOBS=4 bash Scripts/test-flow-live.sh android-suite
```

For a scheduling check on two stopped devices, omit
`TETHER_TEST_FLEET_WARM=1`. The pair stays shut down and there is no
concurrent stream measurement. The single-device native suites that
follow still boot their own emulators in sequence.

Two daemon processes use different host tokens and private AVD homes.
Both use one local pool with slots 1 and 16. Check that two occupancy
markers exist while both leases are live and only the second remains
after the first daemon retires. Both must be absent after the second exits.
The first MCP client holds its device while the second worker boots.
A different control token must be refused on that pinned device. Its
next request explicitly allows the other revision as an alternative.
In warm mode, after both Watch connections deliver a valid PNG, a shared window
samples the hub, both daemons and both MCP processes. Memory pressure
is sampled at the same cadence. The test verifies that both devices
remain busy and both sockets stay open. After one worker retires,
the other must still deliver a new Watch connection's first image.
Each daemon must exit successfully and remove its private AVD home.

Since 947d1403 the resource log includes each emulator process, with
parent PID validation on every sample. It omits in-guest accounting and
browser rendering. Two daemons on one Mac exercise scheduling and isolation
within that host. Separate Macs, real network conditions and more
sessions require independent checks.

### Including emulator CPU and RSS, 16 December 2026

[Raw counters](watch-pair-guests-2026-12-16.json) from 947d1403 with
13f70c86 debug binaries. Repeat the warm command above with
`TETHER_TEST_FLEET_LOGIN=1`. M5 Pro, 18 logical CPUs, 24 GiB,
macOS 27.2.1, AC power, no thermal warning reported at setup. Android 15
API 35, Emulator 37.3.10, Pixel 5, audio off, two private headless
workers on one shared development Mac. The hub and viewers used loopback
WS. An unrelated emulator was present and excluded from the counters.

Both Watch connections delivered a 591 × 1280 PNG before sampling.
Over the next 10569 ms the viewers received 0 and 15 additional frames.
The fixture took 11 samples at about one-second intervals. Memory pressure
was normal throughout those samples. CPU is cumulative process time
divided by wall time, with 100% equal to one logical CPU. Zero is subject
to the centisecond resolution of Darwin `ps`.

| Process | CPU ms | CPU % | Observed RSS range (MiB) |
|---|---:|---:|---:|
| Hub | 40 | 0.4 | 15.0–18.7 |
| First daemon | 2200 | 20.8 | 108.8–155.4 |
| Second daemon | 2390 | 22.6 | 197.6–274.5 |
| First MCP | 0 | 0.0 | 11.9–11.9 |
| Second MCP | 0 | 0.0 | 11.9–12.6 |
| First emulator | 43030 | 407.1 | 3178.7–3616.7 |
| Second emulator | 57710 | 546.0 | 2923.6–4128.7 |

The two emulator processes alone averaged about 9.5 logical CPUs in
this short window soon after boot. RSS can include shared pages. These
figures neither measure steady state nor establish safe host capacity.
The first guest exited while its neighbor retained its original process
and served another Watch frame. The second guest then exited and both
private homes were removed. One successful trial, no cancellations.

### Six consecutive windows, 16 December 2026

[Raw counters](watch-pair-minute-2026-12-16.json) from 58b417b0 with
the same binaries, hardware, AC power and runtime as the preceding check.
Repeat with `TETHER_TEST_FLEET_LOGIN=1 TETHER_TEST_TWO_WORKER_WINDOWS=6`
added to the warm pair command. One to six windows are supported, default
one. The initial interval is at the root of the JSON. The other intervals
are in `later`. Pressure samples and frame counts span the whole trial.

| Window | Wall ms | Both emulators CPU % | Both daemons CPU % | Hub CPU % | First emulator peak RSS MiB | Second emulator peak RSS MiB |
|---|---:|---:|---:|---:|---:|---:|
| 1 | 10598 | 966.8 | 44.6 | 0.4 | 3277.3 | 3680.4 |
| 2 | 10568 | 878.9 | 48.2 | 0.5 | 3077.1 | 3800.4 |
| 3 | 10539 | 626.2 | 39.9 | 0.3 | 2980.4 | 3818.3 |
| 4 | 10513 | 368.7 | 38.0 | 0.3 | 1937.3 | 3658.6 |
| 5 | 10460 | 284.8 | 36.7 | 0.3 | 2109.7 | 3296.2 |
| 6 | 10457 | 22.5 | 37.0 | 0.3 | 2080.0 | 2779.4 |

Both connections remained open for 63135 ms of measured intervals.
The viewers received 2 and 37 additional PNGs with no scripted motion.
Pressure stayed normal across 66 samples. Both guests exited independently.
The marked decline in emulator CPU makes timing relative to boot important.
A single quiet final interval cannot establish steady-state CPU. Repeat
under sustained input before selecting concurrency limits.

### Two local pool slots, 16 December 2026

[Raw counters](watch-pair-pool-2026-12-16.json) from harness 6c2f267e
and debug binaries built at 0823f94b. Repeat the warm pair command with
`TETHER_TEST_FLEET_LOGIN=1 TETHER_TEST_TWO_WORKER_WINDOWS=3`. One M5 Pro,
18 logical CPUs, 24 GiB, macOS 27.2.1, Android 15, Emulator 37.3.10.
Another emulator process was already running outside the test. Its resource
usage is excluded from the process samples but contributes to host pressure.

| Window | Wall ms | Both emulators CPU % | Both daemons CPU % | Hub CPU % | Slot 1 guest peak RSS MiB | Slot 16 guest peak RSS MiB |
|---|---:|---:|---:|---:|---:|---:|
| 1 | 10684 | 909.0 | 45.8 | 0.6 | 2083.4 | 2833.6 |
| 2 | 10691 | 833.9 | 52.7 | 0.5 | 1935.1 | 2189.0 |
| 3 | 10703 | 710.0 | 43.7 | 0.4 | 1752.8 | 2785.9 |

Two earlier attempts stopped at warning pressure before provisioning
the pair. The successful trial needed no wait before either start.
All 33 samples during the 32,078 ms of simultaneous Watch showed warning
pressure. Both viewers received a 591 × 1280 PNG, then 1 and 38 more
respectively without scripted input. After slot 1 retired, slot 16 retained
its guest and served a new viewer. Both markers and private homes cleared.
This validates independent retirement under pressure. It cannot establish
a safe density or steady-state frame rate.

### Local warm pair, 16 December 2026

[Raw counters](watch-pair-2026-12-16.json) from fa96adc2 with 618105ae
debug binaries, M5 Pro 24 GiB, Android 15 API 35, loopback WS. Two
independent private AVDs booted in 16421 and 16068 ms. Both delivered
591 × 1280 PNGs before a 10904 ms common window. There were 0 and 17
additional frames respectively. Unchanged images can be suppressed.
All 11 pressure readings were warning (2). Other workloads including
an unrelated emulator were active. An earlier attempt stopped at the
normal-pressure precondition. Do not size a pool from this observation.

| Process | CPU % of one core | RSS median MiB | peak sampled | last |
|---|---:|---:|---:|---:|
| Hub | 0.73 | 10.97 | 15.08 | 12.30 |
| Left daemon | 23.84 | 67.47 | 157.78 | 105.58 |
| Right daemon | 27.51 | 158.38 | 197.09 | 160.25 |
| MCP one | 0.00 | 1.91 | 3.06 | 1.89 |
| MCP two | 0.00 | 3.36 | 12.17 | 3.34 |

CPU is 100 × process CPU milliseconds / window milliseconds. A zero
delta at counter resolution can hide brief activity. RSS samples can
share pages and exclude the emulators. No aggregate memory estimate.

### Pool restart regression run, 16 December 2026

[Raw counters](watch-pair-dd4c8f8e.json) from harness a6619000 with
dd4c8f8e debug binaries on the same M5 Pro, Android 15 and loopback WS.
An unrelated emulator was active. Run with JDK, SDK and Node as above.

```sh
TETHER_TEST_FLEET_WORKER=1 TETHER_TEST_FLEET_WARM=1 \
TETHER_TEST_TWO_WORKERS=1 TETHER_TEST_FLEET_LOGIN=1 JOBS=4 \
bash Scripts/test-flow-live.sh android-suite
```

Both watches delivered 591 × 1280 PNGs. During the 10,848 ms shared
window, the viewers received 0 and 20 additional frames. All 11 pressure
samples were warning. Guest rows cover the identified emulator processes
only. The independent retirement checks passed with both slots empty.
This single window cannot establish a safe concurrency limit.

| Process | CPU % of one core | RSS median MiB | peak sampled | last |
|---|---:|---:|---:|---:|
| Hub | 0.55 | 13.88 | 16.52 | 13.34 |
| Daemon 1 | 22.95 | 71.53 | 100.11 | 60.22 |
| Daemon 16 | 24.52 | 147.61 | 198.92 | 186.94 |
| Guest 1 | 328.63 | 1243.69 | 1455.14 | 1186.97 |
| Guest 16 | 413.99 | 1526.19 | 1849.81 | 1509.62 |
| MCP 1 | 0.00 | 4.11 | 4.16 | 4.11 |
| MCP 2 | 0.00 | 11.72 | 13.36 | 4.69 |

## Tap to Watch PNG, 16 December 2026

Harness b28be1c1, debug binaries 618105ae on the same M5 Pro and
runtimes as above. Node 26.8.1, Xcode 27.2, JDK and Android SDK with
platform 35 and build-tools 35.0.0. Caddy on PATH for WSS. Run each
command separately, then repeat with TETHER_TEST_FLEET_HTTPS=1.
Use a shell with ANDROID_HOME set to the SDK and JAVA_HOME set to the JDK.

```sh
node --test Scripts/fixtures/fleet-input/timing.test.mjs
TETHER_TEST_FLEET_INPUT=1 JOBS=4 bash Scripts/test-flow-live.sh android-frame
TETHER_TEST_FLEET_INPUT=1 JOBS=4 bash Scripts/test-flow-live.sh ios-frame
```

Each run builds a temporary app and verifies the generated device name
and serial or UDID before installing. An initial blue PNG must arrive.
After a 350 ms gap the client taps (120, 240) on the pinned target.
Measure from just before the MCP call to the first matching Watch binary
message in Node, before decoding. Require a successful reply and alternate
red and blue for ten taps. The decoder checks all 16 central samples in an
8 × 8 sRGB image. A lost response or missing color stops the sequence.
The harness verifies the same revision is busy and then free on disconnect.

Loopback WS uses the initial account. WSS uses a QA account behind a
local Caddy proxy with a temporary test certificate. MCP stays on loopback.
Each cell uses one lease on a new booted virtual device, audio off.
Shared host load varied. This measures the PNG Watch update cadence
and transport together with input execution. It excludes browser paint,
Web Remote H.264, WAN effects and human perception. The fixed gap can
align with periodic capture. These runs cannot isolate TLS overhead.
Nearest rank on ten taps selects the maximum for both p95 and p99.

| Device | Watch | Dimensions | p50 ms | p95 ms | p99 ms | Samples in order (ms) |
|---|---|---|---:|---:|---:|---|
| Pixel 5 Android 15 | WS | 591 × 1280 | 233.5 | 239.03 | 239.03 | 230.88, 233.38, 234.45, 236.44, 226.3, 239.03, 229.67, 237.3, 234.06, 233.5 |
| Pixel 5 Android 15 | WSS | 591 × 1280 | 235.06 | 300.09 | 300.09 | 300.09, 235.37, 235.9, 229.26, 235.41, 230.79, 238.68, 230.89, 235.06, 230.22 |
| iPhone 17 iOS 26.3 | WS | 589 × 1280 | 160.84 | 354.99 | 354.99 | 142.86, 242.02, 354.99, 89.84, 166.3, 90.08, 177.36, 89.41, 160.84, 241.67 |
| iPhone 17 iOS 26.3 | WSS | 589 × 1280 | 150.24 | 246.95 | 246.95 | 130.29, 231.25, 215.27, 246.95, 203.85, 98.27, 150.24, 88.55, 177.7, 84.67 |

## Delayed daemon connection, 16 December 2026

These local trials isolate the Mac link from the client link. A loopback TCP
relay on the daemon side delays chunks in **both directions** by a configured
50 ms. The baseline connects directly. The relay preserves order and allows
16 concurrent delayed chunks per direction with stream backpressure. Its
timers can run late. TCP connection establishment, loss, jitter, bandwidth
constraints and cross-machine routing are outside this experiment. MCP uses
loopback and Watch uses local Caddy WSS throughout.

Same host, OS, Xcode, device profiles, decoder and tap position as the
ten-tap experiment. Debug binaries built from the code at 6cd8216a.
Node 26.8.1, Caddy 2.10.0, OpenSSL 4.1.0, JDK 25. The short series used
c3fb37cf. For 100 taps, bdf0a7f0 varies the pause before each tap to reduce
synchronization with the Watch capture cadence. For zero-based index i,
the pause is `251 + 2 × ((37 × i) mod 100)` ms. This averages 350 ms.
Each trial opens one fresh lease, with device audio off. Each tap waits
for both acknowledgement and a matching color before the next pause.

With the SDK and JDK environment from the previous section, run sequentially.

```sh
make standalone-cli fleet-cli DEBUG=1 JOBS=4
export TETHER_TEST_FLEET_HTTPS=1 TETHER_TEST_FLEET_INPUT=1 JOBS=4
export FLOW_IOS=26-3 FLOW_ANDROID_API=35
for platform in android ios; do
    TETHER_TEST_INPUT_SAMPLES=100 bash Scripts/test-flow-live.sh "$platform-frame"
    TETHER_TEST_INPUT_SAMPLES=100 TETHER_TEST_LINK_DELAY_MS=50 bash Scripts/test-flow-live.sh "$platform-frame"
done
```

The initial ten-tap trials used a fixed 350 ms gap, iOS first, delayed
then direct. Two subsequent direct Android trials failed before the first
red response. The second trial (8ad4c59d) found no click in the synthetic
app's log after the first acknowledged tap. No tap was replayed. The
earlier app drew blue during startup. For the next trials, 39de345e waits
for window focus and completion of the Android entry animation before
drawing blue. The exact cause of the earlier misses remains unconfirmed.

All eight completed trials are in [the raw sample file](watch-delay-2026-12-16.jsonl).
Each row below gives the configured one-way delay, number of successful
taps, a single grant and initial PNG measurement, then nearest-rank
tap-to-PNG percentiles. All durations are milliseconds. The two incomplete
Android trials above are excluded from the distributions. Trial order
matches the rows. iOS uses 589 × 1280 PNGs and Android 591 × 1280.

| Platform | Delay | Taps | Grant | First PNG after grant | Tap p50 | Tap p95 | Tap p99 |
|---|---:|---:|---:|---:|---:|---:|---:|
| iOS | 50 | 10 | 455.23 | 3131.9 | 353.35 | 463.48 | 463.48 |
| iOS | 0 | 10 | 97.05 | 2806.01 | 174.63 | 236.43 | 236.43 |
| Android | 50 | 10 | 319.49 | 646.64 | 271.51 | 393.3 | 393.3 |
| Android | 0 | 10 | 2.77 | 441.18 | 233.85 | 238.68 | 238.68 |
| Android | 0 | 100 | 3.23 | 485.5 | 208.33 | 301.35 | 308.79 |
| Android | 50 | 100 | 317.96 | 607.62 | 281.88 | 362.9 | 395.48 |
| iOS | 0 | 100 | 99.72 | 2990.98 | 119.24 | 238.76 | 277.04 |
| iOS | 50 | 100 | 538.79 | 2859.27 | 313.29 | 412.46 | 429.4 |

AC power throughout the sampled endpoints. macOS reported normal memory
pressure before and after each completed trial and no recorded thermal
warning at the end. No continuous telemetry during these runs. There
were 440 successful tap samples across eight leases. Taps within a
lease are correlated. Comparing the long runs, the median increased by
194.05 ms on iOS and 73.55 ms on Android. These differences include
capture cadence, input processing and scheduling. One grant per trial
cannot establish tail latency for allocation. These results cover Watch
PNGs on one Mac. Browser rendering, Web Remote H.264, a real WAN and
independent host contention still require measurement.

## Suite admission and cold starts, 16 December 2026

[Raw samples in execution order](suite-timings-2026-12-16.jsonl) from
77b5e1d7 with dbdfcb71 Fleet CLI and 58a13242 daemon and hub, all debug.
One M5 Pro Mac with 24 GiB RAM, macOS 27.2.1, Xcode 27.2, Node 26.8.1.
AC power throughout. No recorded thermal warning at the start or end.
Other workloads shared the machine. No continuous thermal, CPU or memory
sampling during these trials. Loopback HTTP and WebSocket without traffic
shaping. No browser, audio or video recording. One lease at a time.

Run in a fresh shell with the Android SDK and both runtimes installed.

```sh
set -e
export FLOW_IOS=26-3 FLOW_ANDROID_API=35 JOBS=4
export ANDROID_HOME="${ANDROID_HOME:-$HOME/Library/Android/sdk}"
make standalone-cli fleet-cli DEBUG=1 JOBS=4
for trial in 1 2 3 4 5; do
    bash Scripts/test-flow-live.sh ios-suite
    bash Scripts/test-flow-live.sh android-suite
done
for trial in 1 2 3; do
    TETHER_TEST_FLEET_WORKER=1 TETHER_TEST_FLEET_WARM=1 \
        bash Scripts/test-flow-live.sh android-suite
done
```

Ten shared cold suites used newly created iPhone 17 simulators on iOS 26.3
and Pixel 5 emulators on Android 15 API 35. Three dedicated Android trials
each retired an unclaimed worker before running two jobs on distinct
prebooted emulators. Between jobs the hub restarted with a policy change
and only the second account had access. All 16 jobs had a single grant,
returned a valid Watch PNG, refused a competing command, reported JUnit
results and confirmed native shutdown or retirement. Zero failed or
cancelled trials. The three unclaimed workers are excluded from the table.

| Device | n | Metric (ms) | p50 | p95 | p99 |
|---|---:|---|---:|---:|---:|
| iOS cold | 5 | Admission | 5.384 | 5.803 | 5.803 |
| | | Boot request | 9853.740 | 9962.103 | 9962.103 |
| | | CLI launch to PNG | 12773.775 | 13153.608 | 13153.608 |
| | | Watch to PNG | 1981.836 | 2133.008 | 2133.008 |
| Android cold | 5 | Admission | 1.496 | 1.687 | 1.687 |
| | | Boot request | 16093.365 | 16244.475 | 16244.475 |
| | | CLI launch to PNG | 16394.009 | 16553.739 | 16553.739 |
| | | Watch to PNG | 155.736 | 189.822 | 189.822 |
| Android warm | 6 | Preboot before CLI | 13861 | 14921 | 14921 |
| | | Admission | 2.916 | 3.373 | 3.373 |
| | | CLI launch to PNG | 1400.210 | 1823.852 | 1823.852 |
| | | Watch to PNG | 377.781 | 492.998 | 492.998 |

Nearest rank on each column independently. Both tail percentiles equal
the maximum at these sample counts. Raw times use microseconds.
Admission and boot request use the CLI monotonic clock and the boundaries
in [the CLI guide](../docs/fleet-cli.md). For warm jobs, match the last
two daemon `Private worker boot ms` samples to the two jobs in order.
These durations cover local verification, warm-up and inventory refresh,
before hub registration. They exclude AVD creation and have millisecond
precision. No boot command was dispatched on a warm grant.

The Node harness times CLI spawn to first Watch PNG, including discovery,
proofs, reporting, driver startup and checking the linked Watch. The
Watch interval starts just before opening that connection. Both end on
receipt of the first binary message, checked for PNG structure and dimensions
(589×1280 iOS and 591×1280 Android). Neither includes rendering. The warm
driver also checks app state and permissions before opening Watch. Different
probes and host policies limit comparisons. These samples do not establish
capacity, network latency, warm iOS performance or a production target.

## Alternating accounts on one booted device, 16 December 2026

Local harness cef73537, debug tools built at bf405c21. Apple M5 Pro,
24 GiB, macOS 27.2.1, Xcode 27.2, Node 26.8.1, Caddy 2.10.0,
OpenSSL 4.1.0. Run separately with the Android SDK and runtimes installed.

```sh
make standalone-cli fleet-cli DEBUG=1 JOBS=4
export JOBS=4 TETHER_TEST_FLEET_HTTPS=1 TETHER_HANDOFF_SAMPLES=100
FLOW_IOS=26-3 bash Scripts/test-flow-live.sh ios-frame
FLOW_ANDROID_API=35 bash Scripts/test-flow-live.sh android-frame
```

Two local MCP processes use separate QA and admin credentials on loopback.
A QA browser session cookie authenticates Watch over local Caddy WSS.
Each run warms one fresh shared device with a QA claim and a validated PNG.
The other account requests the same session and revision with an eight-second
wait. The holder starts disconnecting after a nominal 100 ms. The next grant
must arrive after release starts. Node opens Watch on grant, checks a fresh
URL and PNG structure, then checks that the previous URL reports ended.
The accounts alternate 100 times. Both runs passed, including retirement
of the final link and inventory returning to free at the same revision.

[Samples and resource windows](handoffs-2026-12-16.jsonl) use performance.now()
in the harness. Each row gives nearest-rank p50 / p95 / p99 / max in ms.
Release to grant subtracts requestToReleaseStartMs from requestToGrantMs
after rounding to hundredths. Release acknowledgement is measured separately.
The request includes client and transport costs. Arrival at the hub queue
was not timestamped. PNG receipt precedes validation and excludes decoding
and display. Images were 589 × 1280 on iOS and 591 × 1280 on Android.

| Interval | iOS 26.3 | Android 15 |
| --- | --- | --- |
| Request to release start | 101.29 / 102.57 / 103.43 / 104.88 | 101.73 / 102.51 / 102.72 / 103.02 |
| Request to grant | 110.67 / 118.84 / 129.83 / 143.37 | 104.79 / 106.45 / 107.96 / 108.56 |
| Release start to acknowledgement | 1.78 / 4.94 / 14.76 / 18.75 | 1.20 / 1.50 / 2.67 / 4.23 |
| Release start to grant | 9.05 / 17.21 / 28.33 / 38.49 | 2.90 / 4.50 / 6.44 / 6.57 |
| Grant to first PNG | 250.80 / 306.12 / 333.23 / 352.30 | 240.88 / 246.51 / 248.67 / 249.83 |

Darwin ps sampled 11 times over the first 10.774 s on iOS and 10.476 s
on Android. Each cell gives CPU time as a percentage of one core over that
window and peak sampled RSS in MiB, including shared pages.

| Device | Hub | Daemon | QA MCP | Admin MCP |
| --- | --- | --- | --- | --- |
| iOS | 1.6% / 15.8 | 10.4% / 84.0 | 0.3% / 13.3 | 0.3% / 13.4 |
| Android | 1.0% / 28.3 | 24.8% / 314.8 | 0.2% / 14.8 | 0.2% / 14.8 |

Other workloads shared the Mac. Memory pressure reached warning during iOS
and returned to normal before Android. iOS bootstatus took 31.073 s outside
the sample. Guest, proxy and helper memory are excluded. These measurements
cover one device per run, with no WAN or hosted runners. They cannot establish
device density, fairness across Macs or a service-level guarantee.

## Native input after owner loss, 16 December 2026

Run from the Fleet worktree on a Mac with the Xcode and Android SDK
prerequisites above. The harness verifies a generated test name, device
identity and machine-wide test locks. Each command creates its own guest.
Keep the Android SDK in ANDROID_HOME and use JDK 17 or later.

```sh
make standalone-cli fleet-cli DEBUG=1 JOBS=4
(
  export JOBS=4 TETHER_TEST_FLEET_RACE=1 TETHER_TEST_FLEET_INPUT=1 TETHER_TEST_FLEET_KEYBOARD=1
  FLOW_IOS=26-3 bash Scripts/test-flow-live.sh ios-frame
  FLOW_ANDROID_API=35 bash Scripts/test-flow-live.sh android-frame
)
```

Two clients race a pinned revision. The winner must be the only owner.
A waiting successor must see the first Watch end when that owner exits,
receive its own Watch, then release the hold. The harness checks that the
device is free again before installing a temporary test app. A third hold
on the same target gets a blue frame, sends ten taps and waits for each
red or blue change using the timing method above. Timing excludes the
keyboard test. The initial grant times refer to this third hold.

For the keyboard check the test reads the UI tree, taps the synthetic
field by label and verifies the on-screen keyboard. On iOS, deliberate
toggles must demonstrate both directions and restore the state observed
after focus. On Android, focus opens the IME and hide_keyboard dismisses
it. Check the field readout against the entire non-secret test string.
On failure only read-only observations may repeat. The last screenshot
uses the test client's explicit screenshot permission. The report contains
counts, timings and state flags. It excludes the tree and image.

Since E423, a hidden iOS keyboard after hardware input requires a focused
exact edit and at least 2500 ms of matching hidden observations within
the same 10 s window. In this case the test issues one additional show
request and records `keyboardHiddenAfterTyping` as true. Both paths must
verify the complete focused value with the software keyboard visible.
If the keyboard was initially hidden after focus, the final dismissal must
also preserve the value. No second text submission is allowed.

Since E427, the iOS fixture records `typeReplyMs` from the single typing
request until its reply. First use can include reading and writing the
guest's AutoFill settings and checking for a password sheet. The reply
must arrive in under 60 s on the original lease with Watch open. The 10 s
window to observe the exact edit starts after the reply. Both intervals
count toward the existing 180 s interactive budget. This timing includes
guest setup and cannot measure the delay for an individual keystroke.

### Preliminary observations

E374, debug binaries with the 7eaca1fd keyboard routing and 522f920c fixture
series on the M5 Pro above. Local unshaped loopback WS. Node 26.8.1, Xcode
27.2, one new guest per run. Other jobs shared this machine. These early
trials allowed taps anywhere on the background. The first iOS trial used
text containment and the original frame title. Neither trial establishes
coordinate accuracy. Each row has ten samples from a single lease.

| Guest | Grant ms | Grant to PNG ms | Tap min / median / max ms | Largest Watch PNG bytes | Final screenshot bytes | Largest observed tree bytes |
|---|---:|---:|---|---:|---:|---:|
| iPhone 17, iOS 26.3 | 82.48 | 373.97 | 86.42 / 168.425 / 217.45 | 93,056 | 57,777 | 9,443 |
| Pixel 5, Android 15 arm64 | 2.70 | 276.81 | 225.49 / 235.435 / 245.16 | 84,096 | 17,920 | 1,946 |

Watch size is the largest delivered binary message during that hold.
Screenshot size is the decoded PNG. Tree size counts UTF-8 bytes of
the returned text or the test client's reserialized object. These figures
exclude WebSocket headers, outer JSON, encoding overhead and intermediate
chunks. They are observations for one simple app. They cannot justify
maximum payloads, a latency guarantee or a safe device density.

### Targeted touch and field readback

E378, local 16 December rerun using the commands and conditions above,
debug binaries through cf1ada81 and 76fd6452 fixtures. The color changes
only for touches within 12 display points on each axis of (120, 240).
The native edit callback reports the whole field in a separate label.
iOS waits for focus and stable keyboard visibility before toggling.
An earlier fixed-delay trial reached all ten taps and failed during
keyboard startup. The following successful trials each used a new guest.

| Guest | Grant ms | Grant to PNG ms | Tap min / median / max ms | Largest Watch PNG bytes | Final screenshot bytes | Largest observed tree bytes |
|---|---:|---:|---|---:|---:|---:|
| iPhone 17, iOS 26.3 | 123.85 | 411.54 | 94.98 / 208.72 / 241.12 | 99,792 | 61,750 | 9,694 |
| Pixel 5, Android 15 arm64 | 3.96 | 218.06 | 232.89 / 237.04500000000002 / 238.31 | 84,153 | 17,935 | 1,946 |

```csv
platform,tap1_ms,tap2_ms,tap3_ms,tap4_ms,tap5_ms,tap6_ms,tap7_ms,tap8_ms,tap9_ms,tap10_ms
ios,203,241.12,198.29,217.89,231.54,214.44,154.84,101.36,94.98,240.77
android,232.89,238.31,235.74,237.28,237.74,236.57,236.2,237.52,236.81,237.83
```

These are single-lease observations under shared host load. Neither the
desktop nor a mobile browser decoded the frames in this measurement.

### First iOS tree on a new simulator

Since E414, the interactive iOS keyboard test calls `query_ui_tree` once
after the ten taps and before timing keyboard transitions. The host may
enable guest accessibility and wait for the application to respond at this
point. The read must complete within 60 seconds and still find the empty
Pulse field with the keyboard hidden. It runs on the original hold, with
Watch open. A second read starts the normal keyboard test, with the same
10 seconds per observed change and the original 180 seconds for the
interactive part of the drill. A failed read still fails the test.

The E414 run used one fresh iPhone 17 on iOS 26.3 with the commands in
Interactive circuit measurements. Local setup took 24.612 s for boot
status and 12.195 s for Pulse. The first tree took 4965 ms. The hold took
139.02 ms to acquire and 412.28 ms more to the first Watch PNG. The test
received 25 additional frames. The largest Watch PNG was 99897 bytes.
This one run cannot identify the cause of the earlier hosted timeout.

### Direct Android agent coverage

The [hosted Android job](../.github/workflows/fleet-android-agent.yml)
uses an ephemeral Ubuntu runner, KVM and an API 35 Google APIs x86_64
emulator. It starts the production Android mirroring agent, decodes the
H.264 stream with ffmpeg, sends one center tap over the control channel
and requires blue then red frames from the test app. It closes control,
video and process streams and checks that the guest agent exits. The
forward and temporary guest are removed by their owning wrappers.
The guest uses the full-screen timing target without keyboard controls.

For a local test use the [probe instructions](../Scripts/fixtures/android-agent-ci/probe.py)
with a fresh temporary AVD. Run the offline checks separately.

```sh
Scripts/heavy.sh python3 -B Scripts/fixtures/android-agent-ci/test_probe.py
```

At 6ed93326 the local API 35 arm64 trial verified blue and red at 888 ×
1920 and a largest H.264 packet of 10,187 bytes. A prior trial saw both
colors but timed out waiting for the shell with its third stream still
open. Matching the client’s three-stream close verified guest process
exit and forwarding cleanup. This directly exercises the DEX video and
input path. The full Fleet lease and authenticated Watch tests use a
Mac host and a separate path. The self-hosted Mac job remains restricted
to trusted default-branch dispatches. See E375 for runner status.

## Interactive circuit measurements on 16 December 2026

E388. Debug build on the same M5 Pro, 24 GiB, macOS 27.2.1, Xcode 27.2,
Node 26.8.1, AC and shared load. Fresh Pixel 5 Android 15 ARM64 and
iPhone 17 iOS 26.3, one run each. Loopback, no added delay. The simulator
boot status took 34.104 s and boot verification finished after 36.105 s.
Reproduce in a shell with the SDKs and Java configured.

```sh
make standalone-cli fleet-cli DEBUG=1 JOBS=4
export TETHER_TEST_FLEET_RACE=1 TETHER_TEST_FLEET_INPUT=1
export TETHER_TEST_FLEET_KEYBOARD=1 TETHER_TEST_FLEET_WIRE=1
FLOW_ANDROID_API=35 JOBS=4 bash Scripts/test-flow-live.sh android-frame
FLOW_IOS=26-3 JOBS=4 bash Scripts/test-flow-live.sh ios-frame
```

The hub counts complete nonempty binary WebSocket messages on each leg
of the interactive MCP lease after the ownership race. Received counts are
before splitting reads. Submitted counts are after chunking and acceptance
by the local sink. They cannot establish delivery. Excludes control traffic,
empty half-closes, headers and the separate Watch socket. Only aggregate
counts and maxima are emitted by the opt-in debug build at stream teardown.

| Guest | Hub peer | Received | Largest received, B | Submitted | Largest submitted, B |
|---|---|---:|---:|---:|---:|
| ios | mac | 127 | 65536 | 136 | 50 |
| ios | mcp | 130 | 154 | 133 | 65536 |
| android | mac | 101 | 65536 | 120 | 50 |
| android | mcp | 110 | 154 | 112 | 23811 |

Successful keyboard transitions, exact typed value and ten targeted taps
per run. Durations are milliseconds to grant, then to first valid Watch PNG,
then individual tap requests to arrival of the first matching image.
PNG, screenshot and accessibility tree sizes are application bytes.

```csv
platform,grant_ms,first_png_ms,max_png_B,screenshot_B,max_tree_B,tap1_ms,tap2_ms,tap3_ms,tap4_ms,tap5_ms,tap6_ms,tap7_ms,tap8_ms,tap9_ms,tap10_ms
ios,124.96,560.7,100411,62018,9694,164.85,227.04,98,162.35,96.88,170.05,223.47,86.07,169.21,83.79
android,3.12,222.24,84337,17822,1946,152.61,234.9,235.81,236.79,238.64,232.35,235.57,230.92,231.71,235.16
```

These runs used the original Android animation readiness callback. An
earlier Android attempt failed before the first blue image. It has no
latency samples. This is a two-guest sizing check with sequential runs.
It does not bound future workloads, test packet loss or include a
browser paint. Large screenshots may span several circuit messages.

### Cold Android activity checks on 16 December

E391, same local host and SDK. The direct API 35 arm64 job builds the
production DEX and the test APK, starts a new Pixel 5 for each attempt
and uses the probe instructions above. A window could be focused but
never report an animation completion. On another run, Android recreated
the activity between blue and input and the single tap produced no click.
Both failed. The fixture now also recognizes a frame submitted during the
same focus interval and preserves the target color across recreation.
The probe waits for two seconds of stable focus and activity events and
rechecks both before sending input. Startup is excluded from the tap
measurements. No diagnostic includes a raw window dump or Android log.

| Direct trial | Largest H.264 packet, B | Decoded size | Clicks |
|---|---:|---|---:|
| Stable focus 1 | 29562 | 888 × 1920 | 1 |
| Stable focus 2 | 13048 | 888 × 1920 | 1 |
| Stable focus 3 | 13048 | 888 × 1920 | 1 |
| Stable focus 4 | 27210 | 888 × 1920 | 1 |
| Plus event history checks 1 | 29115 | 888 × 1920 | 1 |
| Plus event history checks 2 | 29228 | 888 × 1920 | 1 |

Each successful run saw two activity instances, one blue-to-red
transition, agent exit, forwarding removal and temporary AVD cleanup.
The production Fleet path used a separate arm64 emulator with keyboard
controls and the E388 flags. It took 3.38 ms to grant and another
222.83 ms to the first Watch PNG. The ten input samples in milliseconds
were 137.46, 238.18, 225.19, 236.44, 230.87, 229.63, 238.87, 239.58,
235.32 and 237.29. Neither trial type establishes hosted x86_64 results.

### Hosted Android agent on 16 December 2026

[Linux run 49807193598](https://github.com/ldakhoa/tether/actions/runs/49807193598)
at e25d00fa used the GitHub-hosted Ubuntu 24.04 x86_64 runner, KVM,
a new Android 35 Google APIs AVD and the production agent. The Pulse
activity had focus with the screen on and keyguard off after one
instance. The guest reported 1080 × 2340. The decoder saw blue at
888 × 1920 before the single tap and red by frame 14. Its largest H.264
packet was 26,608 bytes. Activity events were create, animation and
one click. The agent exited, the forward was removed, the emulator
exited and the disposable AVD directory was removed.

Reproduce via the Fleet Android agent workflow on the same revision.
It runs Scripts/fixtures/android-agent-ci/hosted.py with the pinned
runner and SDK checks in .github/workflows/fleet-android-agent.yml.
Log timestamps include decoding and reporting overhead. Do not treat
their difference as tap latency. This job bypasses the Mac, the Fleet
hub, and the Watch PNG path.

## Native feature selection on 16 December 2026

E402. Same local hardware, debug tools and two commands as E388. One fresh
Pixel 5 Android 15 and one fresh iPhone 17 iOS 26.3. Before claiming the
interactive lease the MCP client filtered for UI tree and log support,
plus rotation on Android or app data on iOS. It checked the exact revision
of the provisioned target. Both verified the competing owners, Watch
retirement, keyboard and ten tap responses. All times below are milliseconds
on loopback. First PNG is measured from grant. Tap times end at the first
matching PNG. Peak message sizes refer to the two named hub directions.

| Guest | Watch size | Grant | First PNG | Tap median | Tap max | From Mac, B | To MCP, B | Free GiB, start / low / end |
|---|---|---:|---:|---:|---:|---:|---:|---|
| android | 591 × 1280 | 3.31 | 221.07 | 236.62 | 291.7 | 65536 | 24075 | 12.98 / 12.80 / 14.41 |
| ios | 589 × 1280 | 108.14 | 546.18 | 222.365 | 288.41 | 65536 | 65536 | 14.49 / 4.78 / 13.11 |

```csv
platform,grant_ms,first_png_ms,max_png_B,screenshot_B,max_tree_B,tap1_ms,tap2_ms,tap3_ms,tap4_ms,tap5_ms,tap6_ms,tap7_ms,tap8_ms,tap9_ms,tap10_ms
android,3.31,221.07,84314,18019,1946,291.7,236.38,238.28,234.85,236.42,236.82,238.25,238.57,230.93,234.45
ios,108.14,546.18,847542,61848,9695,288.41,222.4,219.97,247.46,222.33,218.13,223.34,214.83,232.2,217.24
```

iOS boot status took 30.321 s and input fixture preparation took 15070 ms.
The first iOS attempt (E401) missed the initial tree deadline and produced
no successful latency sample. The result above is a fresh guest after
cleaning generated build files. Both simulator removals were confirmed.
The boot status check, preparation and enrollment are outside the tap timer.
For storage, record Python `shutil.disk_usage(".").free` at startup, about
once a second while the entire test command runs and on process exit.
The shared volume includes other builds and delayed filesystem reclamation.
These observations cannot isolate per-device storage or prove a safe density.
This is a single successful run per platform. No hosted latency is inferred.

## Isolated keyboard measurements on 16 December 2026

E411. Use the E388 commands and test settings on the same M5 Pro, local
loopback and debug binaries at 40c17729. Run once with an iPhone 17 on
iOS 26.3 and four times on separate Pixel 5 API 35 Google APIs ARM64
emulators. iOS boot status took 29.414 s. Pulse preparation took 15.158 s.
The simulator was removed. The iOS result here is local. GitHub job
[153526444424](https://github.com/ldakhoa/tether/actions/runs/49827533855/job/153526444424)
failed its interactive and cold-suite checks on that revision.

An earlier fresh Android control trial failed after ten verified taps.
The editor had focus. Six key-downs reached the view before input method
processing. No dispatch or edit followed. The empty value remained at the
ten-second limit. No input was replayed. As in AndroidFrameworkFieldTests,
the keyboard fixture now disables stylus handwriting on its temporary AVD
before launching Pulse and checks the setting. This excludes one source
of first-use interference. It does not identify the cause of every dropped
key or establish reliability with handwriting enabled. The final Android row
also pins adb operations to the original transport. The emulator processes
exited. No developer setting or device was changed.

The table lists milliseconds for grant, first PNG after grant and each
tap to the first matching Watch image. Sizes are bytes. Each successful
run includes handoff, ten distinct color transitions, keyboard display,
one text submission, exact readback and dismissal with the text intact.
These are Watch measurements. Browser frame sizes are a separate experiment.

```csv
platform,grant_ms,first_png_ms,max_png_B,screenshot_B,max_tree_B,tap1_ms,tap2_ms,tap3_ms,tap4_ms,tap5_ms,tap6_ms,tap7_ms,tap8_ms,tap9_ms,tap10_ms
ios,63.7,368.99,99687,61607,9710,307.37,224.78,219.13,220.8,235.12,298.99,222.89,234.17,234.75,223
android,3.08,222.51,84247,17982,1946,131.54,239.15,236.16,234.56,236.85,236.5,238.49,234.75,237.03,233.78
android,3.66,222.52,84229,17785,1946,232.17,233.54,236.69,236.1,237.08,236.25,237.99,238.09,234.32,238.4
android,3.25,222,84240,17751,1946,227.74,235.28,235.38,233.5,239.27,236.5,233.63,237.48,227.82,227.5
android,3.02,221.16,84426,17784,1946,106,238.09,231.05,231.85,237,237.36,233.86,240.03,228.88,238.76
```

## Joining and resuming Web Remote on 16 December 2026

E413. On the same M5 Pro, the 40c17729 debug binaries and the E412 fixtures
with this probe, use Chrome 159.0.8154.107 with agent-browser 0.45.1 and the
built Web Remote. Use the SDKs and JDK from the interactive circuit check.
The opt-in flag requires local loopback. Every invocation creates an isolated
browser profile, QA member and guest. No permissions on a personal browser
or shared emulator are needed.

```sh
make standalone-cli fleet-cli standalone-web DEBUG=1 JOBS=4
export TETHER_TEST_FLEET_RACE=1 TETHER_TEST_FLEET_INPUT=1
export TETHER_TEST_FLEET_KEYBOARD=1 TETHER_TEST_FLEET_WIRE=1
export TETHER_TEST_FLEET_BROWSER_WIRE=1
FLOW_ANDROID_API=35 JOBS=4 bash Scripts/test-flow-live.sh android-frame
FLOW_IOS=26-3 JOBS=4 bash Scripts/test-flow-live.sh ios-frame
```

Each row describes one document with one clean WebSocket. The first page
includes initial pairing. The reload retains the same hold. An agent cannot
obtain it until the user ends it. Sent and received are whole WebSocket
messages, counted in the browser. The inner Mac circuit still uses chunks
up to 64 KiB. The page's bounded `?bench` recorder counts encoded video
payload bytes received by Connection and records decoded canvas draws.
The first two times start at the document time origin and round to the
nearest millisecond. The difference uses unrounded times. They exclude
the dashboard click and do not measure display scanout. Requests count
explicit keyframe requests observed by the recorder. Receipt of a keyframe
does not demonstrate which component triggered it.

```csv
platform,document,sent_count,max_sent_B,received_count,max_received_B,keyframes,max_key_B,deltas,max_delta_B,first_key_ms,first_draw_ms,key_to_draw_ms,keyframe_requests
android,first,18,97,29,2748,1,1296,0,0,729,810,80.8,0
android,resumed,13,96,22,2814,1,1296,0,0,97,120,23,0
ios,first,18,99,25,4554,1,2071,0,0,2399,2548,149.2,0
ios,resumed,15,99,27,4554,1,2071,1,798,207,232,25.4,0
```

The Pulse screen is almost static. A single join and reload per platform
cannot establish peak payloads, motion latency, sustained resource use,
recovery from packet loss or performance over a remote link. The separate
Watch trial then verifies ten taps and an exact field readback over MCP.
