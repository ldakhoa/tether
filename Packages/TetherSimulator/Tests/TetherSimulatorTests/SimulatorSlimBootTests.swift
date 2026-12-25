import Darwin
import Foundation
import Testing
import TetherCore

@testable import TetherSimulator

struct SimulatorSlimBootTests {
    private func temporaryDirectory() throws -> URL {
        let url = FileManager.default.temporaryDirectory.appending(path: "slim-\(UUID().uuidString)", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        return url
    }

    @Test func iPhonesAndIPadsFrom18_5BootSlim() {
        for version in ["18.5", "18.5.1", "18.6", "26.3", "26.3.1", "27.0", "27.1"] {
            #expect(SimulatorSlimBoot.supports(platform: "iOS", runtimeVersion: version), "iOS \(version)")
        }
        #expect(SimulatorSlimBoot.supports(platform: "iPadOS", runtimeVersion: "27.0"))
        #expect(SimulatorSlimBoot.supports(platform: "iPadOS", runtimeVersion: "18.5"))
        #expect(!SimulatorSlimBoot.supports(platform: "iOS", runtimeVersion: "18.4"))
        #expect(!SimulatorSlimBoot.supports(platform: "iPadOS", runtimeVersion: "17.5"))
        for platform in ["watchOS", "tvOS", "visionOS", "android", "macOS", "", nil] {
            #expect(!SimulatorSlimBoot.supports(platform: platform, runtimeVersion: "27.0"), "\(platform ?? "nil")")
        }
        for version in [nil, "", "27", "bad", "27..0", "27.0.1.2", "27.+1"] {
            #expect(!SimulatorSlimBoot.supports(platform: "iOS", runtimeVersion: version), "\(version ?? "nil")")
        }
    }

    @Test func slimBootsUseTheServiceTierGate() {
        for platform in DevicePlatform.allCases {
            for version in ["17.5", "18.4", "18.5", "26.3", "27.1"] {
                #expect(
                    SimulatorSlimBoot.supports(platform: platform.rawValue, runtimeVersion: version)
                        == SimulatorServiceTier.supports(platform: platform, version: version))
            }
        }
    }

    @Test func slimmingKeepsOtherEntries() throws {
        let original = try PropertyListSerialization.data(
            fromPropertyList: ["com.apple.pairedsyncd": false, "com.apple.triald": false], format: .xml, options: 0)
        let slimmed = try #require(
            try PropertyListSerialization.propertyList(from: SimulatorSlimBoot.slimmed(original), format: nil) as? [String: Bool])
        #expect(slimmed["com.apple.pairedsyncd"] == false)
        #expect(slimmed["com.apple.triald"] == true)
        #expect(SimulatorSlimBoot.disabledServices.allSatisfy { slimmed[$0] == true })
        #expect(!SimulatorSlimBoot.disabledServices.contains("com.apple.apsd"))
    }

    @Test func restoreBringsBackTheExactBytes() throws {
        let root = try temporaryDirectory(), pending = try temporaryDirectory()
        let store = SimulatorSlimBoot.storeURL(udid: "U", root: root)
        try FileManager.default.createDirectory(at: store.deletingLastPathComponent(), withIntermediateDirectories: true)
        let original = Data("<plist><dict/></plist>".utf8)
        try original.write(to: store)
        try SimulatorSlimBoot.prepare(udid: "U", storeRoot: root, pending: pending)
        #expect(FileManager.default.contents(atPath: store.path) != original)
        SimulatorSlimBoot.restore(udid: "U", storeRoot: root, pending: pending)
        #expect(FileManager.default.contents(atPath: store.path) == original)
        #expect(try FileManager.default.contentsOfDirectory(atPath: pending.path).isEmpty)
    }

    @Test func restoreRemovesAStoreThatDidNotExist() throws {
        let root = try temporaryDirectory(), pending = try temporaryDirectory()
        let store = SimulatorSlimBoot.storeURL(udid: "U", root: root)
        try SimulatorSlimBoot.prepare(udid: "U", storeRoot: root, pending: pending)
        #expect(FileManager.default.fileExists(atPath: store.path))
        SimulatorSlimBoot.restore(udid: "U", storeRoot: root, pending: pending)
        #expect(!FileManager.default.fileExists(atPath: store.path))
    }

    @Test func recoveryRestoresWhatADeadProcessLeftSlim() throws {
        let root = try temporaryDirectory(), pending = try temporaryDirectory()
        let store = SimulatorSlimBoot.storeURL(udid: "U", root: root)
        try FileManager.default.createDirectory(at: store.deletingLastPathComponent(), withIntermediateDirectories: true)
        let original = Data("<plist><dict/></plist>".utf8)
        try original.write(to: store)
        try SimulatorSlimBoot.prepare(udid: "U", storeRoot: root, pending: pending)
        #expect(try Data(contentsOf: store) != original)
        // The process died here; the next one recovers on launch.
        SimulatorSlimBoot.recoverInterruptedBoots(pending: pending, storeRoot: root)
        #expect(try Data(contentsOf: store) == original)
        #expect(try FileManager.default.contentsOfDirectory(atPath: pending.path).isEmpty)
    }

    @Test func aSecondPrepareKeepsTheFirstBackup() throws {
        let root = try temporaryDirectory(), pending = try temporaryDirectory()
        let store = SimulatorSlimBoot.storeURL(udid: "U", root: root)
        try FileManager.default.createDirectory(at: store.deletingLastPathComponent(), withIntermediateDirectories: true)
        let original = Data("<plist><dict/></plist>".utf8)
        try original.write(to: store)
        try SimulatorSlimBoot.prepare(udid: "U", storeRoot: root, pending: pending)
        try SimulatorSlimBoot.prepare(udid: "U", storeRoot: root, pending: pending)  // an interrupted boot, retried
        SimulatorSlimBoot.restore(udid: "U", storeRoot: root, pending: pending)
        #expect(FileManager.default.contents(atPath: store.path) == original)
    }

    @Test func readsTheCanaryFromPrintDisabled() {
        #expect(SimulatorSlimBoot.isCanaryDisabled(printDisabledOutput: "\tdisabled services = {\n\t\t\"com.apple.triald\" => disabled\n\t}"))
        #expect(!SimulatorSlimBoot.isCanaryDisabled(printDisabledOutput: "\tdisabled services = {\n\t\t\"com.apple.triald\" => enabled\n\t}"))
        #expect(!SimulatorSlimBoot.isCanaryDisabled(printDisabledOutput: ""))
    }

    @Test func explicitServiceTiersAreIndependentOfTheLegacyPreference() throws {
        for platform in [DevicePlatform.iOS, .iPadOS] {
            for version in ["18.5", "18.5.1", "18.10", "19.0", "26.3"] {
                #expect(SimulatorServiceTier.supports(platform: platform, version: version))
            }
        }
        for platform in [DevicePlatform.android, .tvOS, .watchOS, .visionOS] {
            #expect(!SimulatorServiceTier.supports(platform: platform, version: "26.3"))
        }
        for version in [nil, "18.4.99", "17.9", "26", "bad", "18..5", "18.5.1.2", "18.5-beta", "18.+6"] {
            #expect(!SimulatorServiceTier.supports(platform: .iOS, version: version))
        }
        let old = try JSONDecoder().decode(BootOptions.self, from: Data(#"{"slim":true}"#.utf8))
        #expect(old == BootOptions(slim: true))
        let requested = BootOptions(serviceTier: .init(.slim, keep: [.push, .appStore]))
        #expect(try JSONDecoder().decode(BootOptions.self, from: JSONEncoder().encode(requested)) == requested)
        #expect(throws: DecodingError.self) {
            try JSONDecoder().decode(SimulatorServiceTier.self, from: Data(#"{"name":"slim","keep":["com.apple.triald"]}"#.utf8))
        }
    }

    @Test func eachFeatureExemptsItsServicesAndNeverAddsNewDisables() {
        let stock = SimulatorSlimBoot.services(for: .init(.stock))
        let lean = Set(SimulatorSlimBoot.services(for: .init(.lean)))
        let slim = Set(SimulatorSlimBoot.services(for: .init(.slim)))
        #expect(stock.isEmpty)
        #expect(lean.isStrictSubset(of: slim))
        #expect(lean.contains("com.apple.siriactionsd"))
        for label in ["apsd", "storekitd", "contactsd", "chronod", "healthd", "swcd", "cloudd", "akd", "searchd", "assetsd", "passd"] {
            #expect(!lean.contains("com.apple.\(label)"))
            #expect(slim.contains("com.apple.\(label)"))
        }
        for feature in SimulatorServiceTier.Feature.simulator {
            let keeping = SimulatorSlimBoot.services(for: .init(.slim, keep: [feature]))
            #expect(Set(keeping).isStrictSubset(of: slim))
            #expect(keeping.contains(SimulatorSlimBoot.canary))
            #expect(keeping == Set(keeping).sorted())
        }
        let keeping = SimulatorSlimBoot.services(for: .init(.slim, keep: [.appStore, .reminders, .homekit]))
        for label in ["storekitd", "appstored", "passd", "apsd", "calaccessd", "remindd", "homed", "cdpd", "cloudd"] {
            #expect(!keeping.contains("com.apple.\(label)"))
        }
        #expect(keeping.contains("com.apple.contactsd"))
        #expect(!slim.contains("com.apple.SpringBoard"))
    }

    @Test func servicesThatMustStayOnAreNeverDisabled() {
        let never = SimulatorSlimBoot.neverDisabled
        #expect(never == ["com.apple.sharingd", "com.apple.assistantd", "com.apple.gamed"])
        #expect(never.isDisjoint(with: SimulatorSlimBoot.disabledServices))
        var tiers: [SimulatorServiceTier] = SimulatorServiceTier.Name.allCases.map { .init($0) }
        for name in SimulatorServiceTier.Name.allCases {
            tiers += SimulatorServiceTier.Feature.simulator.map { .init(name, keep: [$0]) }
            tiers.append(.init(name, keep: SimulatorServiceTier.Feature.simulator))
        }
        for tier in tiers {
            #expect(never.isDisjoint(with: SimulatorSlimBoot.services(for: tier)), "\(tier)")
        }
        // Even a caller that passes them gets a store that leaves them on.
        let store = try? PropertyListSerialization.propertyList(
            from: SimulatorSlimBoot.slimmed(nil, services: Array(never) + ["com.apple.triald"]), format: nil) as? [String: Bool]
        #expect(store == ["com.apple.triald": true])
    }

    @Test func widgetButtonsKeepLinkdOn() {
        let linkd = "com.apple.linkd"
        #expect(!SimulatorSlimBoot.disabledServices.contains(linkd))
        #expect(!SimulatorSlimBoot.services(for: .init(.lean)).contains(linkd))
        #expect(SimulatorSlimBoot.services(for: .init(.slim)).contains(linkd))
        #expect(!SimulatorSlimBoot.services(for: .init(.slim, keep: [.widgets])).contains(linkd))
        #expect(!SimulatorSlimBoot.services(for: .init(.slim, keep: [.siri])).contains(linkd))
    }

    @Test func preparingAnotherProfileAfterInterruptionUsesTheOriginalStore() throws {
        let root = try temporaryDirectory(), pending = try temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: root); try? FileManager.default.removeItem(at: pending) }
        let store = SimulatorSlimBoot.storeURL(udid: "U", root: root)
        try FileManager.default.createDirectory(at: store.deletingLastPathComponent(), withIntermediateDirectories: true)
        let original = try PropertyListSerialization.data(fromPropertyList: ["other": true, "com.apple.apsd": false], format: .binary, options: 0)
        try original.write(to: store)
        for tier in [SimulatorServiceTier(.slim), .init(.slim, keep: [.push]), .init(.lean)] {
            try SimulatorSlimBoot.prepare(udid: "U", services: SimulatorSlimBoot.services(for: tier), storeRoot: root, pending: pending)
            let entries = try #require(try PropertyListSerialization.propertyList(from: Data(contentsOf: store), format: nil) as? [String: Bool])
            #expect(entries["other"] == true)
            #expect(entries["com.apple.apsd"] == (tier.name == .slim && tier.keep.isEmpty))
        }
        #expect(SimulatorSlimBoot.restore(udid: "U", storeRoot: root, pending: pending))
        #expect(try Data(contentsOf: store) == original)
        let malformed = try PropertyListSerialization.data(fromPropertyList: ["unexpected"], format: .binary, options: 0)
        try malformed.write(to: store)
        #expect(throws: (any Error).self) { try SimulatorSlimBoot.prepare(udid: "U", storeRoot: root, pending: pending) }
        #expect(try Data(contentsOf: store) == malformed)
        try Data().write(to: store)
        #expect(throws: (any Error).self) { try SimulatorSlimBoot.prepare(udid: "U", storeRoot: root, pending: pending) }
        #expect(try Data(contentsOf: store).isEmpty)
        #expect(try FileManager.default.contentsOfDirectory(atPath: pending.path).isEmpty)
    }

    @Test func aBootAcceptsOnlyOnePrivateRegularStore() throws {
        let root = try temporaryDirectory(), pending = try temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: root); try? FileManager.default.removeItem(at: pending) }
        let store = SimulatorSlimBoot.storeURL(udid: "U", root: root)
        let folder = store.deletingLastPathComponent()
        let other = root.appending(path: "other.plist")
        let initial = try SimulatorSlimBoot.slimmed(nil, services: ["example"])
        let files = FileManager.default
        try initial.write(to: other)
        try files.createDirectory(at: folder, withIntermediateDirectories: false)
        func refuse() throws {
            #expect(throws: (any Error).self) { try SimulatorSlimBoot.prepare(udid: "U", storeRoot: root, pending: pending) }
            #expect(try files.contentsOfDirectory(atPath: pending.path).isEmpty)
            #expect(try Data(contentsOf: other) == initial)
            try files.removeItem(at: store)
        }
        try files.createSymbolicLink(at: store, withDestinationURL: other)
        try refuse()
        try files.linkItem(at: other, to: store)
        try refuse()
        try #require(mkfifo(store.path, 0o600) == 0)
        try refuse()
        try Data(count: SimulatorStateFile.maximumSize + 1).write(to: store)
        try refuse()
        try files.removeItem(at: folder)
        try files.createSymbolicLink(at: folder, withDestinationURL: pending)
        #expect(throws: (any Error).self) { try SimulatorSlimBoot.prepare(udid: "U", storeRoot: root, pending: pending) }
        #expect(try files.contentsOfDirectory(atPath: pending.path).isEmpty)
    }

    @Test func recoveryReplacesADamagedRegularFileWithoutReadingIt() throws {
        let root = try temporaryDirectory(), pending = try temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: root); try? FileManager.default.removeItem(at: pending) }
        let store = SimulatorSlimBoot.storeURL(udid: "U", root: root)
        let files = FileManager.default
        try files.createDirectory(at: store.deletingLastPathComponent(), withIntermediateDirectories: false)
        for saved in [false, true] {
            let original = try SimulatorSlimBoot.slimmed(nil, services: ["example"])
            if saved { try original.write(to: store) }
            for size in [0, SimulatorStateFile.maximumSize + 1] {
                try SimulatorSlimBoot.prepare(udid: "U", storeRoot: root, pending: pending)
                try Data(count: size).write(to: store)
                #expect(SimulatorSlimBoot.restore(udid: "U", storeRoot: root, pending: pending))
                if saved {
                    #expect(try Data(contentsOf: store) == original)
                } else {
                    #expect(!files.fileExists(atPath: store.path))
                }
                #expect(try files.contentsOfDirectory(atPath: pending.path).isEmpty)
            }
        }
    }

    @Test func recoveryLeavesARemovedFolderAloneWhenNoStoreExisted() throws {
        let root = try temporaryDirectory(), pending = try temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: root); try? FileManager.default.removeItem(at: pending) }
        let folder = SimulatorSlimBoot.storeURL(udid: "U", root: root).deletingLastPathComponent()
        try SimulatorSlimBoot.prepare(udid: "U", storeRoot: root, pending: pending)
        try FileManager.default.removeItem(at: folder)
        #expect(SimulatorSlimBoot.restore(udid: "U", storeRoot: root, pending: pending))
        #expect(!FileManager.default.fileExists(atPath: folder.path))
        #expect(try FileManager.default.contentsOfDirectory(atPath: pending.path).isEmpty)
    }

    @Test func aPendingBootRestoresOnlyIntoTheOriginalFolderWithoutLinks() throws {
        let root = try temporaryDirectory(), pending = try temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: root); try? FileManager.default.removeItem(at: pending) }
        let files = FileManager.default
        let store = SimulatorSlimBoot.storeURL(udid: "U", root: root)
        let original = try SimulatorSlimBoot.slimmed(nil, services: ["example"])
        try files.createDirectory(at: store.deletingLastPathComponent(), withIntermediateDirectories: false)
        try original.write(to: store)
        try SimulatorSlimBoot.prepare(udid: "U", storeRoot: root, pending: pending)
        try files.removeItem(at: store)
        let other = root.appending(path: "other")
        try Data([1, 2, 3]).write(to: other)
        try files.createSymbolicLink(at: store, withDestinationURL: other)
        #expect(!SimulatorSlimBoot.restore(udid: "U", storeRoot: root, pending: pending))
        #expect(try Data(contentsOf: other) == Data([1, 2, 3]))
        #expect(try Data(contentsOf: pending.appending(path: "U.plist")) == original)
        try files.removeItem(at: store)
        try files.linkItem(at: other, to: store)
        #expect(!SimulatorSlimBoot.restore(udid: "U", storeRoot: root, pending: pending))
        try files.removeItem(at: store)
        try #require(mkfifo(store.path, 0o600) == 0)
        #expect(!SimulatorSlimBoot.restore(udid: "U", storeRoot: root, pending: pending))
        try files.removeItem(at: store)
        let folder = store.deletingLastPathComponent()
        try files.removeItem(at: folder)
        try files.createSymbolicLink(at: folder, withDestinationURL: pending)
        #expect(!SimulatorSlimBoot.restore(udid: "U", storeRoot: root, pending: pending))
        #expect(try files.contentsOfDirectory(atPath: pending.path) == ["U.plist"])
        try files.removeItem(at: folder)
        try files.createDirectory(at: folder, withIntermediateDirectories: false)
        SimulatorSlimBoot.recoverInterruptedBoots(pending: pending, storeRoot: root)
        #expect(try Data(contentsOf: store) == original)
        #expect(try files.contentsOfDirectory(atPath: pending.path).isEmpty)
    }

    @Test func failedRestorationKeepsTheBackupForRecovery() throws {
        let root = try temporaryDirectory(), pending = try temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: root); try? FileManager.default.removeItem(at: pending) }
        let store = SimulatorSlimBoot.storeURL(udid: "U", root: root)
        let backup = pending.appending(path: "U.plist")
        try SimulatorSlimBoot.prepare(udid: "U", storeRoot: root, pending: pending)
        try FileManager.default.removeItem(at: store)
        try FileManager.default.createDirectory(at: store, withIntermediateDirectories: false)
        let unrelated = store.appending(path: "unrelated")
        try Data([1, 2, 3]).write(to: unrelated)
        #expect(!SimulatorSlimBoot.restore(udid: "U", storeRoot: root, pending: pending))
        #expect(try Data(contentsOf: unrelated) == Data([1, 2, 3]))
        #expect(FileManager.default.fileExists(atPath: backup.path))
        try FileManager.default.removeItem(at: store)
        SimulatorSlimBoot.recoverInterruptedBoots(pending: pending, storeRoot: root)
        #expect(!FileManager.default.fileExists(atPath: backup.path))
        #expect(!FileManager.default.fileExists(atPath: store.path))
    }

    @Test func bootIdentityForgetsPreviousExemptions() throws {
        let root = try temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: root) }
        let store = SimulatorBootState(directory: root)
        let profile = SimulatorServiceTier(.slim, keep: [.push, .photos])
        store.update(udid: "U", bootTime: "old") { $0.slim = true; $0.serviceTier = profile }
        #expect(SimulatorBootState(directory: root).record(udid: "U", bootTime: "old")?.serviceTier == profile)
        #expect(store.record(udid: "U", bootTime: "new") == nil)
        store.update(udid: "U", bootTime: "new") { $0.slim = true }
        #expect(store.record(udid: "U", bootTime: "new")?.serviceTier == nil)
    }

    @Test func aTierTurnsOffWhatACallerNamesBesideItsOwn() throws {
        let lean = Set(SimulatorSlimBoot.services(for: .init(.lean)))
        let less = Set(SimulatorSlimBoot.services(for: .init(.lean, except: [.photos])))
        #expect(!lean.contains("com.apple.assetsd"))
        #expect(less.contains("com.apple.assetsd"))
        #expect(less.isSuperset(of: lean))
        #expect(less.isDisjoint(with: SimulatorSlimBoot.neverDisabled))
        // As a hub sends it, and as one from before did.
        let decode = { try JSONDecoder().decode(SimulatorServiceTier.self, from: Data(($0 as String).utf8)) }
        #expect(try decode(#"{"name":"lean","keep":[],"except":["photos"]}"#) == .init(.lean, except: [.photos]))
        #expect(try decode(#"{"name":"lean","keep":["push"]}"#) == .init(.lean, keep: [.push]))
    }

    // MARK: What a Mac adds (`--slim-keep`, `--slim-disable`)

    @Test func theServicesAMacMayTurnOffAreOnesTheSlimTierAlreadyDoes() {
        let optional = Set(SimulatorSlimBoot.optionalServices.map { "com.apple.\($0)" })
        #expect(optional.isSubset(of: SimulatorSlimBoot.services(for: .init(.slim))))
        #expect(optional.isDisjoint(with: SimulatorSlimBoot.disabledServices))
        #expect(optional.isDisjoint(with: SimulatorSlimBoot.neverDisabled))
    }

    @Test func aMacsOwnListsChangeOnlySlimStarts() {
        let plain = SimulatorSlimBoot.services(for: .init(.slim, keep: [.push]))
        #expect(!plain.contains("com.apple.apsd"))
        let more = SimulatorSlimBoot.services(for: .init(.slim, keep: [.push]), disable: ["swcd", "apsd", "sharingd"])
        // The feature that is kept wins, and a service that is not on the list is not touched.
        #expect(!more.contains("com.apple.apsd"))
        #expect(!more.contains("com.apple.sharingd"))
        #expect(more.contains("com.apple.swcd"))
        #expect(SimulatorSlimBoot.services(for: .init(.lean), disable: ["swcd"]) == SimulatorSlimBoot.services(for: .init(.lean)))
        #expect(SimulatorSlimBoot.services(for: .init(.stock), disable: ["swcd"]).isEmpty)
    }

    @Test func aSlimSimulatorKeepsAndDisablesWhatTheMacSays() {
        #expect(SimulatorSlimBoot.slimServices(keep: [], disable: []) == SimulatorSlimBoot.disabledServices)
        let disabled = SimulatorSlimBoot.slimServices(keep: [], disable: ["apsd", "sharingd"])
        #expect(Set(disabled) == Set(SimulatorSlimBoot.disabledServices).union(["com.apple.apsd"]))
        #expect(!SimulatorSlimBoot.slimServices(keep: [.push], disable: ["apsd"]).contains("com.apple.apsd"))
        #expect(SimulatorSlimBoot.disabledServices.contains("com.apple.newsd"))
        #expect(!SimulatorSlimBoot.slimServices(keep: [.news], disable: []).contains("com.apple.newsd"))
    }
}
