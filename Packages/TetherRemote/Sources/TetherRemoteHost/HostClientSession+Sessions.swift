#if os(macOS)
import Foundation
import TetherRemoteKit

extension HostClientSession {
    /// `ShowDevices`, `EndSession` and `TakeOver` (protocol version 10). A host that keeps no
    /// sessions ignores what a client shows and refuses the rest.
    func handleSessionMessage(_ message: ClientMessage) async {
        switch message {
        case .endSession(let requestID, _), .takeOver(let requestID, _):
            link.send(.reply(requestId: requestID, result: .failed(RemoteError(
                code: .unsupported, message: "This Mac does not keep one person per device."
            ))))
        default:
            break
        }
    }
}
#endif
