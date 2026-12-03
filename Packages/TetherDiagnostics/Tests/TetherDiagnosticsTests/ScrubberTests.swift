import Foundation
import Testing
import TetherDiagnostics

@Suite struct ScrubberTests {
    static let identity = HostIdentity(
        homePath: "/Users/pexample", userName: "pexample", fullName: "Pat Example",
        computerName: "Pat’s Test Mac", localHostName: "Pats-Test-Mac", hostName: "Pats-Test-Mac.local")

    func scrubber(extras: [String] = []) -> Scrubber { Scrubber(identity: Self.identity, extraStrings: extras) }

    @Test func homeFolderBecomesTilde() {
        let scrubber = scrubber()
        #expect(scrubber.scrub("/Users/pexample/Library/Logs/x.log") == "~/Library/Logs/x.log")
        #expect(scrubber.scrub("file:///Users/pexample/Desktop/") == "file://~/Desktop/")
        #expect(scrubber.scrub("home is /Users/pexample.") == "home is ~.")
        #expect(scrubber.scrub("{\"path\":\"\\/Users\\/pexample\\/Library\"}") == "{\"path\":\"~\\/Library\"}")
        #expect(scrubber.removed[.homeFolder] == 4)
        // Another folder that merely starts with the same letters is not the home folder, but the name in it still goes.
        let other = Scrubber(identity: HostIdentity(homePath: "/Users/pat", userName: "pat-the-user"), extraStrings: [])
        #expect(other.scrub("/Users/patrick/x") == "/Users/patrick/x")
        #expect(other.removed[.homeFolder] == nil)
    }

    @Test func userAndFullNameBecomeUser() {
        let scrubber = scrubber()
        #expect(scrubber.scrub("owner pexample, also Pat Example and PAT   EXAMPLE") == "owner <user>, also <user> and <user>")
        #expect(scrubber.scrub("pexample@host") == "<user>@host")  // not an email: no domain
        #expect(scrubber.removed[.userName] == 2)
        #expect(scrubber.removed[.fullName] == 2)
    }

    @Test func shortNamesOnlyMatchWholeWords() {
        let scrubber = Scrubber(identity: HostIdentity(homePath: "/Users/al", userName: "al"), extraStrings: [])
        #expect(scrubber.scrub("al said: also all normal, Al.") == "<user> said: also all normal, <user>.")
    }

    @Test func computerAndHostNamesBecomeMac() {
        let scrubber = scrubber()
        let text = "Pat’s Test Mac, Pat's Test Mac, Pats-Test-Mac.local, pats-test-mac, Pats-Test-Mac"
        #expect(scrubber.scrub(text) == "<mac>, <mac>, <mac>, <mac>, <mac>")
        #expect(scrubber.removed[.computerName] == 5)
        #expect(scrubber.scrub("on pats-test-mac.local:8080") == "on <mac>:8080")
    }

    @Test func emailAddressesBecomeEmail() {
        let scrubber = scrubber()
        #expect(scrubber.scrub("mail a.b+c@example.co.uk and x@y.org;") == "mail <email> and <email>;")
        #expect(scrubber.scrub("icon@2x.png") == "icon@2x.png")
        #expect(scrubber.removed[.email] == 2)
    }

    @Test func realDeviceIdentifiersBecomeDeviceID() {
        let scrubber = scrubber()
        #expect(scrubber.scrub("udid 00008110-001A2B3C4D5E601E here") == "udid <device-id> here")
        #expect(scrubber.scrub("old 0123456789abcdef0123456789ABCDEF01234567.") == "old <device-id>.")
        #expect(scrubber.scrub("device=00008030-000C1D2E3F40802E;") == "device=<device-id>;")
        #expect(scrubber.removed[.deviceIdentifier] == 3)
        // A longer hex string is not a UDID.
        #expect(scrubber.scrub("sha256 " + String(repeating: "ab", count: 32)) == "sha256 " + String(repeating: "ab", count: 32))
    }

    @Test func simulatorIdentifiersStay() {
        let scrubber = scrubber()
        let udid = "5B8A2D1C-3E4F-4A6B-9C7D-0123456789AB"
        #expect(scrubber.scrub("device \(udid) booted") == "device \(udid) booted")
        #expect(scrubber.scrub(udid.lowercased()) == udid.lowercased())
        #expect(scrubber.removed.isEmpty)
    }

    @Test func ipAddressesBecomeIPButLoopbackStays() {
        let scrubber = scrubber()
        #expect(scrubber.scrub("peer 192.168.1.20:8080 and 10.0.0.5.") == "peer <ip>:8080 and <ip>.")
        #expect(scrubber.scrub("self 127.0.0.1 127.0.0.53 ::1 [::1]:80") == "self 127.0.0.1 127.0.0.53 ::1 [::1]:80")
        #expect(scrubber.scrub("v6 fe80::1c2b:3d4e:5f60:7182%en0 and 2001:db8::1 and 2001:0db8:85a3:0000:0000:8a2e:0370:7334") == "v6 <ip> and <ip> and <ip>")
        #expect(scrubber.scrub("mapped ::ffff:192.0.2.1 end") == "mapped <ip> end")
        #expect(scrubber.removed[.ipAddress] == 6)
    }

    @Test func versionNumbersAndLookalikesStay() {
        let scrubber = scrubber()
        let kept = [
            "macOS 26.3.1 (25D2128)", "Xcode 27.2", "version 1.2.3", "build 17.2.1", "at 12:34:56 today",
            "2026-12-04T10:11:12.345+0700", "std::string and Foo::bar", "1.2.3.4.5", "ratio 3:1", "0.0.0 and 300.1.1.1",
            "Safari 26.2 (21623.1.14.11.9)",
        ]
        for text in kept { #expect(scrubber.scrub(text) == text, "changed: \(text)") }
        #expect(scrubber.removed.isEmpty)
    }

    @Test func macAddressesBecomeMacAddress() {
        let scrubber = scrubber()
        #expect(scrubber.scrub("en0 ether a4:83:e7:12:34:56 and A4-83-E7-12-34-56") == "en0 ether <mac-address> and <mac-address>")
        #expect(scrubber.removed[.macAddress] == 2)
    }

    @Test func extraStringsAreRemoved() {
        let scrubber = scrubber(extras: ["Pat’s iPhone", "Studio Phone"])
        #expect(scrubber.scrub("connected Pat's iPhone and studio phone") == "connected <redacted> and <redacted>")
        #expect(scrubber.removed[.extra] == 2)
    }

    @Test func replacementsAreNeverMatchedAgain() {
        // A user named like a placeholder must not rewrite what was already replaced.
        let scrubber = Scrubber(identity: HostIdentity(homePath: "/Users/email", userName: "email"), extraStrings: [])
        #expect(scrubber.scrub("mail a@b.example.com from email in /Users/email/x") == "mail <email> from <user> in ~/x")
    }

    @Test func countsEveryKindAndNeverTheValues() {
        let scrubber = scrubber()
        _ = scrubber.scrub("/Users/pexample pexample Pat Example Pats-Test-Mac a@b.org 00008110-001A2B3C4D5E601E 1.2.3.4 aa:bb:cc:dd:ee:ff")
        let removed = scrubber.removed
        #expect(removed[.homeFolder] == 1)
        #expect(removed[.userName] == 1)
        #expect(removed[.fullName] == 1)
        #expect(removed[.computerName] == 1)
        #expect(removed[.email] == 1)
        #expect(removed[.deviceIdentifier] == 1)
        #expect(removed[.ipAddress] == 1)
        #expect(removed[.macAddress] == 1)
    }

    @Test func largeTextIsScrubbedQuickly() {
        let line = "{\"path\":\"/Users/pexample/Library/x\",\"peer\":\"10.1.2.3\",\"message\":\"hello world\"}\n"
        let text = String(repeating: line, count: 60_000)  // about 5 MB
        let started = Date()
        let result = scrubber().scrub(text)
        #expect(!result.contains("pexample"))
        #expect(Date().timeIntervalSince(started) < 20)
    }
}
