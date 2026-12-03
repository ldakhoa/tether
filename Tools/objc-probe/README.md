# objc-probe

Dumps the Objective-C classes and protocols of the private frameworks Tether drives
(CoreSimulator, SimulatorKit, AccessibilityPlatformTranslation). Use it after an Xcode update
to see whether a selector Tether relies on moved or changed its signature.

```sh
swiftc -O probe.swift -o /tmp/objc-probe
/tmp/objc-probe class SimDevice SimulatorKit.SimDeviceLegacyHIDClient
/tmp/objc-probe proto SimDisplayIOSurfaceRenderable SimDisplayRenderable
```

`class` prints class (`+`) and instance (`-`) methods with their type encodings; `proto`
prints a protocol's methods. Add framework paths to the `images` array to probe others.
