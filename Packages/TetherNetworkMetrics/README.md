# TetherNetworkMetrics

A small package an app adds so that Tether's Network tab can show its URLSession requests on an
iOS simulator: the method, status, duration and size of each one, with no proxy and no
certificate.

## Adding it to an app

In your app's Xcode project, choose **File → Add Package Dependencies → Add Local** and select
this folder (`Packages/TetherNetworkMetrics` in a Tether checkout). Add the
`TetherNetworkMetrics` product to your app target. Forward the metrics callback from your
`URLSessionTaskDelegate` and use that delegate when creating the session.

```swift
import Foundation
import TetherNetworkMetrics

final class CatalogDelegate: NSObject, URLSessionTaskDelegate {
    func urlSession(
        _ session: URLSession,
        task: URLSessionTask,
        didFinishCollecting metrics: URLSessionTaskMetrics
    ) {
        TetherNetworkMetrics.record(task: task, metrics: metrics, endpoint: "catalog.list")
    }
}

let session = URLSession(configuration: .default, delegate: CatalogDelegate(), delegateQueue: nil)
```

Omit `endpoint` for an unlabeled request. Use a fixed source-code label of up to 64 ASCII
letters, digits, dots, hyphens or underscores. A delegate that handles multiple endpoints can
choose among fixed labels for each task.

## Capturing in Tether

Run a Debug build of your app on an iOS simulator. In Tether, select that simulator and open
**Network → App Metrics → Start Capture**. Give the simulator log stream a moment to connect
before sending a request. Each completed HTTP or HTTPS task logs its method, HTTP status if
available, duration in milliseconds, and request and response byte totals (headers and bodies
across its transactions), plus the optional label. The unified log message contains only those
fields. The package emits them only in Debug builds for the iOS simulator.

Keep the Network tab open while capturing. **Stop Capture** stops adding rows in Tether,
and **Clear** removes the displayed rows. Use **Proxy** in the same tab when you need traffic
inspection, exports, or network conditions.
