set -eu
output="$1"
frameworks=/Library/Developer/PrivateFrameworks
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cd "$(dirname "$0")"
for module in CoreDeviceUtilities CoreDevice CoreDeviceClientSupport; do
    xcrun swiftc -emit-module -enable-library-evolution -module-name "$module" -I "$work" \
        "$module.swift" -emit-module-path "$work/$module.swiftmodule"
done
clients="$frameworks/CoreDevice.framework/Frameworks"
xcrun swiftc -O -parse-as-library -I "$work" -F "$frameworks" -framework CoreDevice \
    -F "$clients" -framework CoreDeviceClientSupport -Xlinker -rpath -Xlinker "$clients" \
    -framework CoreDeviceUtilities Preview.swift \
    ../../Packages/TetherPhysical/Sources/TetherPhysical/Display/DeviceStream/StreamLedger.swift -o "$output"
