import Foundation
import IOKit
import IOKit.usb
import Synchronization

/// Calls `onChange` when an Apple USB device is plugged in or unplugged, using IOKit's
/// documented matching notifications. It says nothing about Wi-Fi devices, so the backend still
/// polls slowly for those.
final class USBDeviceMonitor: @unchecked Sendable {
    // The notification port and iterators are created and released under `lock`; IOKit calls
    // back on `queue`.
    private let lock = NSLock()
    private var port: IONotificationPortRef?
    private var iterators: [io_iterator_t] = []
    private let queue = DispatchQueue(label: "dev.tether.physical.usb")
    private let onChange: @Sendable () -> Void

    static let appleVendorID = 0x05AC

    init(onChange: @escaping @Sendable () -> Void) {
        self.onChange = onChange
    }

    deinit {
        stop()
    }

    /// Starts watching. Returns false when IOKit refused, in which case polling is all there is.
    @discardableResult
    func start() -> Bool {
        lock.lock()
        defer { lock.unlock() }
        guard port == nil else { return true }
        guard let port = IONotificationPortCreate(kIOMainPortDefault) else { return false }
        IONotificationPortSetDispatchQueue(port, queue)
        self.port = port

        let context = Unmanaged.passUnretained(self).toOpaque()
        let callback: IOServiceMatchingCallback = { refcon, iterator in
            guard let refcon else { return }
            let monitor = Unmanaged<USBDeviceMonitor>.fromOpaque(refcon).takeUnretainedValue()
            // Draining the iterator re-arms the notification.
            let changed = USBDeviceMonitor.drain(iterator)
            if changed { monitor.onChange() }
        }
        for type in [kIOFirstMatchNotification, kIOTerminatedNotification] {
            guard let matching = IOServiceMatching("IOUSBHostDevice") as NSMutableDictionary? else { continue }
            matching[kUSBVendorID] = Self.appleVendorID
            var iterator: io_iterator_t = 0
            let result = IOServiceAddMatchingNotification(port, type, matching, callback, context, &iterator)
            guard result == KERN_SUCCESS else { continue }
            // Existing devices are already in the list the backend takes; just arm the iterator.
            _ = Self.drain(iterator)
            iterators.append(iterator)
        }
        return !iterators.isEmpty
    }

    func stop() {
        lock.lock()
        defer { lock.unlock() }
        for iterator in iterators { IOObjectRelease(iterator) }
        iterators.removeAll()
        if let port { IONotificationPortDestroy(port) }
        port = nil
    }

    /// The serial numbers of the Apple devices on USB now, as `serialNumber(forUDID:)` writes them.
    static func attachedSerialNumbers() -> Set<String> {
        guard let matching = IOServiceMatching("IOUSBHostDevice") as NSMutableDictionary? else { return [] }
        matching[kUSBVendorID] = appleVendorID
        var iterator: io_iterator_t = 0
        guard IOServiceGetMatchingServices(kIOMainPortDefault, matching, &iterator) == KERN_SUCCESS else { return [] }
        defer { IOObjectRelease(iterator) }
        var serials: Set<String> = []
        while case let service = IOIteratorNext(iterator), service != 0 {
            defer { IOObjectRelease(service) }
            let property = IORegistryEntryCreateCFProperty(service, "USB Serial Number" as CFString, kCFAllocatorDefault, 0)
            if let serial = property?.takeRetainedValue() as? String { serials.insert(serialNumber(forUDID: serial)) }
        }
        return serials
    }

    /// A UDID as USB reports it: without the dash, and in capitals here so that two can be compared.
    static func serialNumber(forUDID udid: String) -> String {
        udid.trimmingCharacters(in: .controlCharacters.union(.whitespaces)).replacing("-", with: "").uppercased()
    }

    private static func drain(_ iterator: io_iterator_t) -> Bool {
        var changed = false
        while case let service = IOIteratorNext(iterator), service != 0 {
            changed = true
            IOObjectRelease(service)
        }
        return changed
    }
}
