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
