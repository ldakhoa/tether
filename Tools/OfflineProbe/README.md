# OfflineProbe

A tiny iOS simulator app for checking the offline notice: what the app under test sees when the
holder of a simulator takes it offline with the app named (`simulator_network` with `app`, see
[docs/simulator-network.md](../../docs/simulator-network.md)). It keeps one connection
open, opens a new one each second, tries loopback, reads reachability and logs what its
`nw_path_monitor` and `SCNetworkReachability` callbacks report, to `Documents/offline-probe.log`.
Its Swift half does the same through a kept and a new `URLSession`, a kept and a new
`NWConnection`, and an `NWPathMonitor`.

`build.sh <folder>` builds `OfflineProbe.app`. The live test
`OfflineNoticeLiveTests` in `Packages/TetherSimulator` builds it, installs it on a simulator,
starts an echo server and a small HTTP server on the Mac and checks the log while the app goes offline and online:

```sh
TETHER_SIM_TESTS=1 TETHER_SIM_UDID=<udid of a booted TetherTest- simulator> \
  swift test --package-path Packages/TetherSimulator --filter OfflineNoticeLiveTests
```

Run it through `Scripts/with-simulator.sh` and `Scripts/heavy.sh` on a shared Mac.
`TETHER_OFFLINE_TRANSCRIPT=<file>` keeps the app's log.
