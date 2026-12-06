import Foundation
import Security
import Testing
import TetherCore

/// Which builds may keep secrets in the Keychain: only one signed with a team's certificate.
struct CodeSignatureTests {
    private let adHoc = UInt32(SecCodeSignatureFlags.adhoc.rawValue)
    private let runtime = UInt32(SecCodeSignatureFlags.runtime.rawValue)

    @Test func aTeamSignatureIsStable() {
        let kind = CodeSigningKind(teamIdentifier: "ABCDE12345", flags: runtime)
        #expect(kind == .stable(teamIdentifier: "ABCDE12345"))
        #expect(kind.isStable)
    }

    @Test func anAdHocSignatureIsUnstable() {
        // What Xcode makes of the project without a team: ad hoc and linker-signed.
        #expect(CodeSigningKind(teamIdentifier: nil, flags: adHoc | 0x20000) == .unstable)
        #expect(!CodeSigningKind(teamIdentifier: nil, flags: adHoc).isStable)
    }

    @Test func adHocWinsOverATeam() {
        #expect(CodeSigningKind(teamIdentifier: "ABCDE12345", flags: adHoc) == .unstable)
    }

    @Test func noTeamIsUnstable() {
        #expect(CodeSigningKind(teamIdentifier: nil, flags: 0) == .unstable)
        #expect(CodeSigningKind(teamIdentifier: "", flags: runtime) == .unstable)
    }

    @Test func theFixedReaderAnswersWhatItWasGiven() {
        #expect(FixedCodeSignatureReader(.unstable).runningSigningKind() == .unstable)
        #expect(FixedCodeSignatureReader(.stable(teamIdentifier: "ABCDE12345")).runningSigningKind().isStable)
    }

    /// The package test runners in Xcode (`xctest`, `swiftpm-testing-helper`) are signed ad hoc
    /// with no team: the live reader must call that unstable, without starting a process.
    @Test func theTestRunnerIsUnstable() {
        #expect(SecurityCodeSignatureReader().runningSigningKind() == .unstable)
    }
}
