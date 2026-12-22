// The probe's Swift half: what an app sees through URLSession, NWConnection and NWPathMonitor.
// Once a second it writes, through the Objective-C half's log:
//
//   url-kept ok | url-kept failed <code>     a request on one URLSession kept for the whole run
//                                            (its connection is pooled and reused)
//   url-new ok | url-new failed <code>       a request on a new URLSession
//   nw-kept ok | nw-kept failed <reason>     a ping on an NWConnection opened at launch
//   nw-new ok | nw-new failed|waiting <why>  a ping on a new NWConnection
//   swift-current satisfied | unsatisfied    NWPathMonitor.currentPath.status
//
// and, whenever they change:
//
//   swift-path satisfied | unsatisfied       an NWPathMonitor pathUpdateHandler
//   nw-kept state <state>                    the kept NWConnection's state
import Foundation
import Network

@_silgen_name("ProbeWriteLine")
private func probeWriteLine(_ line: UnsafePointer<CChar>)

private func log(_ line: String) { line.withCString { probeWriteLine($0) } }

private func describe(_ status: NWPath.Status) -> String { status == .satisfied ? "satisfied" : "unsatisfied" }

private final class SwiftProbe: @unchecked Sendable {
    private let queue = DispatchQueue(label: "probe.swift")
    private let host: NWEndpoint.Host
    private let port: NWEndpoint.Port
    private let url: URL
    private let keptSession: URLSession
    private let monitor = NWPathMonitor()
    private var kept: NWConnection?
    private var timer: DispatchSourceTimer?

    init(peer: String, port: UInt16, httpPort: UInt16) {
        host = NWEndpoint.Host(peer)
        self.port = NWEndpoint.Port(rawValue: port)!
        url = URL(string: "http://\(peer):\(httpPort)/probe")!
        keptSession = URLSession(configuration: Self.configuration())
    }

    private static func configuration() -> URLSessionConfiguration {
        let configuration = URLSessionConfiguration.ephemeral
        configuration.timeoutIntervalForRequest = 2
        configuration.httpMaximumConnectionsPerHost = 1
        configuration.waitsForConnectivity = false
        return configuration
    }

    func start() {
        monitor.pathUpdateHandler = { path in log("swift-path " + describe(path.status)) }
        monitor.start(queue: queue)
        let connection = NWConnection(host: host, port: port, using: .tcp)
        connection.stateUpdateHandler = { state in log("nw-kept state \(state)") }
        connection.start(queue: queue)
        kept = connection
        let timer = DispatchSource.makeTimerSource(queue: queue)
        timer.schedule(deadline: .now() + 1, repeating: 1)
        timer.setEventHandler { [weak self] in self?.tick() }
        timer.resume()
        self.timer = timer
    }

    private func tick() {
        log("swift-current " + describe(monitor.currentPath.status))
        if let kept { ping(kept, label: "nw-kept", cancelAfter: false) }
        let fresh = NWConnection(host: host, port: port, using: .tcp)
        let settled = Flag()
        fresh.stateUpdateHandler = { [weak self] state in
            switch state {
            case .ready: self?.ping(fresh, label: "nw-new", cancelAfter: true, flag: settled)
            case .waiting(let error): if settled.set() { log("nw-new waiting \(error)"); fresh.cancel() }
            case .failed(let error): if settled.set() { log("nw-new failed \(error)"); fresh.cancel() }
            default: break
            }
        }
        fresh.start(queue: queue)
        queue.asyncAfter(deadline: .now() + 1.5) {
            if settled.set() { log("nw-new failed no answer"); fresh.cancel() }
        }
        request(keptSession, label: "url-kept")
        let session = URLSession(configuration: Self.configuration())
        request(session, label: "url-new")
        session.finishTasksAndInvalidate()
    }

    private func request(_ session: URLSession, label: String) {
        session.dataTask(with: url) { data, response, error in
            if let error = error as NSError? {
                log("\(label) failed \(error.code) \(error.localizedDescription)")
            } else if (response as? HTTPURLResponse)?.statusCode == 200, data == Data("ok".utf8) {
                log("\(label) ok")
            } else {
                log("\(label) failed unexpected answer")
            }
        }.resume()
    }

    private func ping(_ connection: NWConnection, label: String, cancelAfter: Bool, flag: Flag = Flag()) {
        connection.send(content: Data("k".utf8), completion: .contentProcessed { error in
            if let error {
                if flag.set() { log("\(label) failed \(error)") }
                if cancelAfter { connection.cancel() }
                return
            }
            connection.receive(minimumIncompleteLength: 1, maximumLength: 1) { data, _, done, error in
                if flag.set() {
                    if let error { log("\(label) failed \(error)") }
                    else if data?.count == 1 { log("\(label) ok") }
                    else { log("\(label) failed \(done ? "end of stream" : "no data")") }
                }
                if cancelAfter { connection.cancel() }
            }
        })
        queue.asyncAfter(deadline: .now() + 1) {
            if flag.set() { log("\(label) failed no answer") }
        }
    }
}

/// Set once, so each attempt writes one line.
private final class Flag: @unchecked Sendable {
    private let lock = NSLock()
    private var done = false
    func set() -> Bool {
        lock.lock(); defer { lock.unlock() }
        if done { return false }
        done = true
        return true
    }
}

private var probe: SwiftProbe?

@_cdecl("ProbeSwiftStart")
func probeSwiftStart(_ peer: UnsafePointer<CChar>, _ port: Int32, _ httpPort: Int32) {
    let started = SwiftProbe(peer: String(cString: peer), port: UInt16(port), httpPort: UInt16(httpPort))
    probe = started
    started.start()
}
