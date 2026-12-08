# Simulator hinge angle watcher

`TetherDuoAngleWatcher` is a small read-only executable that Tether spawns inside a booted iPhone
Duo simulator (`xcrun simctl spawn`) to follow its CoreMotion hinge angle, including external
changes made in Xcode's Device Hub.

It loads `CoreMotion.framework` dynamically at runtime, checks `CMAngleManager.isAvailable`, and
writes one `angle <degrees>` line to stdout for the first reading and for every later change of at
least 0.5 degrees. When the parent closes stdin, it stops updates and exits cleanly. If the runtime
or device has no hinge sensor, it prints a diagnostic to stderr and exits with status 2.

## Building

```sh
Scripts/heavy.sh Scripts/build-duo-angle-watcher.sh           # when a source changed
Scripts/heavy.sh Scripts/build-duo-angle-watcher.sh --force   # always
```

The output, `Packages/TetherSimulator/DuoAngleWatcher/build/TetherDuoAngleWatcher`, is gitignored
and built universal (arm64 + x86_64) for the iOS Simulator SDK with an ad hoc signature.
