import CoreLocation
import Foundation

/// The Distance row on Your trip: how far the device is from the cabin, following the device's
/// location while the row is on screen. Asks for the location only when the row is pressed.
@MainActor
@Observable
final class DistanceTracker: NSObject, CLLocationManagerDelegate {
    enum State: Equatable, Sendable {
        /// "Show distance"
        case idle
        /// "Locating…"
        case locating
        /// "8,412 km away"
        case away(kilometres: Int)
        /// "You’re here", under one kilometre.
        case here
        /// "Location is off"
        case off
    }

    /// The cabin, on Lago di Braies.
    static let cabin = CLLocationCoordinate2D(latitude: 46.6944, longitude: 12.0853)

    private(set) var state = State.idle
    @ObservationIgnored private var manager: CLLocationManager?
    @ObservationIgnored private var askedForPermission = false
    @ObservationIgnored private var isVisible = false

    /// Your trip appeared: when the app may already use the location (granted beforehand, by
    /// Tether for example), starts by itself. Nothing is logged: `location granted|denied` is
    /// logged only for a press of the row.
    func screenOpened() {
        isVisible = true
        let manager = locationManager()
        if Self.isAllowed(manager.authorizationStatus) {
            start(manager)
        }
    }

    func screenClosed() {
        isVisible = false
        manager?.stopUpdatingLocation()
        if state != .off { state = .idle }
    }

    func press() {
        let manager = locationManager()
        switch manager.authorizationStatus {
        case .notDetermined:
            askedForPermission = true
            manager.requestWhenInUseAuthorization()
        case .denied, .restricted:
            refused()
        default:
            AppLog.info("location granted")
            start(manager)
        }
    }

    private func locationManager() -> CLLocationManager {
        if let manager { return manager }
        let manager = CLLocationManager()
        manager.delegate = self
        manager.desiredAccuracy = kCLLocationAccuracyKilometer
        self.manager = manager
        return manager
    }

    private func start(_ manager: CLLocationManager) {
        guard isVisible else { return }
        if case .idle = state { state = .locating }
        if case .off = state { state = .locating }
        manager.startUpdatingLocation()
    }

    private func refused() {
        AppLog.info("location denied")
        state = .off
    }

    /// The permission was taken away while the row was locating: the row turns off, unlogged,
    /// because `location denied` belongs to a press of the row.
    private func revoked() {
        manager?.stopUpdatingLocation()
        state = .off
    }

    private func update(_ location: CLLocation) {
        let kilometres = Self.kilometres(from: location.coordinate)
        let next: State = kilometres < 1 ? .here : .away(kilometres: Int(kilometres.rounded()))
        guard next != state else { return }
        state = next
        if case .away(let shown) = next {
            AppLog.info("distance km=\(shown)")
        } else {
            AppLog.info("distance km=0")
        }
    }

    private static func isAllowed(_ status: CLAuthorizationStatus) -> Bool {
        status == .authorizedWhenInUse || status == .authorizedAlways
    }

    /// The great-circle (haversine) distance to the cabin, on a sphere of radius 6371 km.
    static func kilometres(from coordinate: CLLocationCoordinate2D) -> Double {
        let radius = 6371.0
        let lat1 = coordinate.latitude * .pi / 180
        let lat2 = cabin.latitude * .pi / 180
        let deltaLat = lat2 - lat1
        let deltaLon = (cabin.longitude - coordinate.longitude) * .pi / 180
        let a = sin(deltaLat / 2) * sin(deltaLat / 2) + cos(lat1) * cos(lat2) * sin(deltaLon / 2) * sin(deltaLon / 2)
        return 2 * radius * asin(min(1, sqrt(a)))
    }

    // CLLocationManager calls its delegate on the thread that made it, the main thread here.

    nonisolated func locationManagerDidChangeAuthorization(_ manager: CLLocationManager) {
        let status = manager.authorizationStatus
        MainActor.assumeIsolated {
            guard askedForPermission, status != .notDetermined else { return }
            askedForPermission = false
            if Self.isAllowed(status) {
                AppLog.info("location granted")
                if let manager = self.manager { start(manager) }
            } else {
                refused()
            }
        }
    }

    nonisolated func locationManager(_ manager: CLLocationManager, didUpdateLocations locations: [CLLocation]) {
        guard let location = locations.last else { return }
        MainActor.assumeIsolated { update(location) }
    }

    nonisolated func locationManager(_ manager: CLLocationManager, didFailWithError error: any Error) {
        let denied = (error as? CLError)?.code == .denied
        MainActor.assumeIsolated {
            if denied { revoked() }
        }
    }
}
