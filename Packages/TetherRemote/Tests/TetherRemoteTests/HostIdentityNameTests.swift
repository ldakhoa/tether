import Foundation
import Testing
import TetherCore
import TetherRemoteHost

/// What the iPhone app sees of a release Mac and a Debug build on the same Mac: two names, and two
/// Keychain services, so two host identities and two sets of pairings.
struct HostIdentityNameTests {
    @Test func theReleaseKeepsTheMacsNameAndItsKeychainService() {
        #expect(RemoteControlServer.advertisedName(computerName: "Pat’s Mac", identity: .release) == "Pat’s Mac")
        #expect(TetherIdentity.release.remoteKeychainService == "dev.tether.Tether.remote")
        // Outside any Tether bundle (this test), the running values are the release's.
        #expect(RemoteControlServer.keychainService == "dev.tether.Tether.remote")
    }

    @Test func aDebugBuildSaysSo() {
        let debug = TetherIdentity.resolving("dev.tether.Tether.debug")
        #expect(RemoteControlServer.advertisedName(computerName: "Pat’s Mac", identity: debug) == "Pat’s Mac (Debug)")
        #expect(debug.remoteKeychainService == "dev.tether.Tether.debug.remote")
    }
}
