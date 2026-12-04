import Foundation
import Testing
import TetherCore

@testable import TetherSimulator

struct SimulatorUserDefaultsTests {
    private let data = "/Users/test/Library/Developer/CoreSimulator/Devices/UDID/data/Containers/Data/Application/AAA"

    @Test func anAppsPreferencesAreTheFileNamedAfterItsBundleIdentifierInItsContainer() {
        #expect(
            SimulatorUserDefaults.preferencesPath(container: data, domain: "com.example.app")
                == "\(data)/Library/Preferences/com.example.app")
    }

    @Test func groupListingsAreReadLineByLineAndOddLinesAreSkipped() {
        let output = "group.b\t/x/Shared/AppGroup/B\ngroup.a\t/x/Shared/AppGroup/A\nsurprise\nno-path\tnot-absolute\n\n"
        let groups = SimulatorUserDefaults.groups(inListing: output)
        #expect(groups.map(\.id) == ["group.b", "group.a"])
        #expect(groups.map(\.path) == ["/x/Shared/AppGroup/B", "/x/Shared/AppGroup/A"])
        #expect(SimulatorUserDefaults.groups(inListing: "").isEmpty)
    }

    @Test func theOwnDomainComesFirstThenGroupsInNameOrder() {
        let locations = SimulatorUserDefaults.locations(
            bundleID: "com.example.app", dataContainer: data, groups: [("group.z", "/g/Z"), ("group.a", "/g/A")])
        #expect(locations.map(\.domain.name) == ["com.example.app", "group.a", "group.z"])
        #expect(locations.map(\.domain.kind) == [.app, .appGroup, .appGroup])
        #expect(locations[1].path == "/g/A/Library/Preferences/group.a")
    }

    @Test func aDomainNameMustBeOneOfTheOnesFoundAndNilMeansTheApp() throws {
        let locations = SimulatorUserDefaults.locations(bundleID: "com.example.app", dataContainer: data, groups: [("group.a", "/g/A")])
        #expect(try SimulatorUserDefaults.location(of: nil, in: locations).domain.name == "com.example.app")
        #expect(try SimulatorUserDefaults.location(of: "  ", in: locations).domain.name == "com.example.app")
        #expect(try SimulatorUserDefaults.location(of: " group.a ", in: locations).domain.name == "group.a")
        // A path is not a domain: it could name any file on the Mac.
        #expect(throws: UserDefaultsProblem.unknownDomain(name: "/etc/passwd", known: ["com.example.app", "group.a"])) {
            try SimulatorUserDefaults.location(of: "/etc/passwd", in: locations)
        }
    }

    /// What `defaults export <path> -` printed on iOS 26.3 for the fixture app after it saved a string.
    private let export = """
        <?xml version="1.0" encoding="UTF-8"?>
        <!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
        <plist version="1.0">
        <dict>
        	<key>blob</key>
        	<data>
        	SGVsbG8=
        	</data>
        	<key>flag</key>
        	<true/>
        	<key>list</key>
        	<array>
        		<string>a</string>
        		<integer>2</integer>
        	</array>
        	<key>ratio</key>
        	<real>2.5</real>
        	<key>when</key>
        	<date>2024-05-06T07:08:09Z</date>
        </dict>
        </plist>
        """

    @Test func anExportBecomesTypedEntries() throws {
        let entries = Dictionary(uniqueKeysWithValues: try SimulatorUserDefaults.entries(fromExport: export).map { ($0.key, $0.value) })
        #expect(entries["blob"] == .data(Data("Hello".utf8)))
        #expect(entries["flag"] == .bool(true))
        #expect(entries["list"] == .array([.string("a"), .integer(2)]))
        #expect(entries["ratio"] == .real(2.5))
        #expect(entries["when"] == .date(Date(timeIntervalSince1970: 1_714_979_289)))
    }

    @Test func anEmptyExportIsNoEntriesAndGarbageIsAnError() throws {
        #expect(try SimulatorUserDefaults.entries(fromExport: "").isEmpty)
        #expect(throws: DeviceError.self) { try SimulatorUserDefaults.entries(fromExport: "not a plist") }
    }

    @Test func theImportDocumentHoldsTheOneKeyWithItsType() throws {
        let document = try SimulatorUserDefaults.importDocument(key: "k", value: .real(1))
        let text = try #require(String(data: document, encoding: .utf8))
        #expect(text.contains("<key>k</key>"))
        #expect(text.contains("<real>1</real>"))
        #expect(!text.contains("<integer>"))
        #expect(throws: UserDefaultsProblem.emptyKey) { try SimulatorUserDefaults.importDocument(key: "", value: .bool(true)) }
    }

    @Test func aMissingDomainIsRecognisedFromWhatDefaultsSays() {
        let missing = ProcessOutput(status: 1, standardOutput: "", standardError: "Domain (/x/y) does not exist")
        let other = ProcessOutput(status: 1, standardOutput: "", standardError: "Operation not permitted")
        #expect(SimulatorUserDefaults.isMissingDomain(missing))
        #expect(!SimulatorUserDefaults.isMissingDomain(other))
    }

    @Test func onlyIOSAndIPadOSSimulatorsAdvertiseTheirPreferences() {
        #expect(SimulatorAppActions.kinds(for: .iOS).contains(.userDefaults))
        #expect(SimulatorAppActions.kinds(for: .iPadOS).contains(.userDefaults))
        #expect(SimulatorAppActions.kinds(for: .watchOS).isEmpty)
    }
}
