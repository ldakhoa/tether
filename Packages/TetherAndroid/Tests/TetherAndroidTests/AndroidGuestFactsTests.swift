import Foundation
import Testing
import TetherCore

@testable import TetherAndroid

struct AndroidGuestFactsTests {
    private static let phone = [
        "tag.id": "google_apis", "abi.type": "arm64-v8a", "hw.device.name": "pixel_9", "hw.lcd.width": "1080",
        "hw.lcd.height": "2424", "hw.lcd.density": "420",
    ]

    private static func avd(_ config: [String: String]) -> AVD {
        let folder = URL(filePath: "/Users/someone/TetherTest-Phone.avd", directoryHint: .isDirectory)
        return AVD(
            name: "TetherTest-Phone", iniURL: folder.appendingPathExtension("ini"), folderURL: folder, config: config,
            systemImageURL: folder)
    }

    @Test func readsWhatTheGuestSays() throws {
        let guest = try #require(AndroidGuestFacts(output: """
            abi=arm64-v8a,armeabi-v7a
            char=emulator,nosdcard
            GLES: Google (Apple), Android Emulator OpenGL ES Translator (Apple M4), OpenGL ES 3.0\r
            """))
        #expect(guest.architectures == ["arm64-v8a", "armeabi-v7a"])
        #expect(guest.characteristics == ["emulator", "nosdcard"])
        #expect(guest.renderer?.hasPrefix("Google (Apple)") == true)
        #expect(guest.serviceTier == nil)
        // A guest that Tether started without some of its apps says so.
        let lean = AndroidGuestFacts(output: "abi=arm64-v8a\nchar=\ntier=lean/mail/com.google.android.youtube")
        #expect(lean?.serviceTier == SimulatorServiceTier(.lean, keep: [.mail]))
        #expect(AndroidGuestFacts(output: "abi=arm64-v8a\ntier=null")?.serviceTier == nil)
        #expect(AndroidGuestFacts(output: "tier=lean//") == nil)
        // A guest that says nothing of its graphics leaves them out.
        #expect(try #require(AndroidGuestFacts(output: "abi=x86_64\nchar=\nGLES:")).renderer == nil)
    }

    @Test(arguments: ["", "abi=\nchar=emulator", "error: device offline"])
    func aFailedReadIsNoAnswer(output: String) {
        #expect(AndroidGuestFacts(output: output) == nil)
    }

    @Test func aGuestAnswersOnlyWhileItRuns() throws {
        let avd = Self.avd(Self.phone)
        let guest = try #require(AndroidGuestFacts(output: "abi=arm64-v8a,armeabi-v7a\nGLES: Mesa, llvmpipe, OpenGL ES 3.2"))
        let off = try #require(
            AndroidBackend.descriptor(for: avd, emulator: nil, isBooted: false, isStarting: false, guest: guest).facts)
        #expect(off.architectures == ["arm64-v8a"])
        #expect(off.renderer == nil && !off.metal)
        #expect(off.deviceType == "pixel_9" && off.maker == nil && off.form == .phone)
        let emulator = try #require(RunningEmulator(fileName: "pid_42.ini", contents: """
            avd.id=TetherTest-Phone
            port.serial=5582
            """))
        let on = try #require(
            AndroidBackend.descriptor(for: avd, emulator: emulator, isBooted: true, isStarting: false, guest: guest).facts)
        #expect(on.architectures == ["arm64-v8a", "armeabi-v7a"])
        #expect(on.renderer == "Mesa, llvmpipe, OpenGL ES 3.2")
        // The tier it was started with is known before the guest has said the rest.
        let lean = AndroidBackend.descriptor(for: avd, emulator: emulator, isBooted: true, isStarting: false, tier: .init(.lean))
        #expect(lean.serviceTier == .init(.lean) && lean.isSlim)
        // Still starting: an answer from before does not count.
        let starting = AndroidBackend.descriptor(for: avd, emulator: emulator, isBooted: false, isStarting: false, guest: guest)
        #expect(starting.facts?.renderer == nil)
    }

    @Test func aDeviceThatCouldBeMadeSaysWhatTheFinishedOneSays() throws {
        let abi = DeviceCatalog.androidSystemImageABI
        let image = SystemImage(
            path: "system-images/android-35/google_apis/\(abi)/", apiLevel: 35, tag: "google_apis",
            tagDisplay: "Google APIs", abi: abi)
        var foreign = image
        foreign.abi = "riscv64"
        let found = AndroidBackend.blueprints(images: [image, foreign])
        #expect(Set(found.map(\.runtimeID)) == [image.path])
        #expect(Set(found.map(\.templateID)).count == found.count)
        #expect(found.allSatisfy { $0.platform == .android && $0.osVersion == "15" && !$0.modelName.isEmpty })
        #expect(found.allSatisfy { $0.facts.architectures == [abi] && !$0.facts.metal })
        // Foldables say so before they are made.
        #expect(Set(found.compactMap(\.facts.form)).isSuperset(of: [.phone, .foldable]))
        // Without any image each profile still says what it would be, and that it waits for one.
        let models = AndroidBackend.models()
        #expect(models.map(\.modelName) == found.map(\.modelName))
        #expect(models.map(\.facts) == found.map(\.facts))
        #expect(models.allSatisfy { $0.systems != nil && $0.runtimeID.isEmpty && $0.osVersion.isEmpty })
    }

    @Test func theFormIsReadAndNeverGuessedFromAName() {
        func form(
            _ change: [String: String] = [:], hinge: Bool = false, characteristics: [String] = []
        ) -> DeviceFacts.Form? {
            DeviceFacts.androidForm(
                config: Self.phone.merging(change) { $1 }, hinge: hinge, characteristics: characteristics)
        }
        #expect(form() == .phone)
        #expect(form(characteristics: ["emulator"]) == .phone)
        #expect(form(hinge: true) == .foldable)
        #expect(form(["hw.device.name": "pixel_9_pro_fold"]) == .phone, "a name is no hinge")
        #expect(form(characteristics: ["tablet"]) == .tablet)
        #expect(form(["hw.lcd.width": "2560", "hw.lcd.height": "1600", "hw.lcd.density": "320"]) == .tablet)
        #expect(form(["hw.lcd.width": "1199", "hw.lcd.height": "1920", "hw.lcd.density": "320"]) == .phone)
        #expect(form(["tag.id": "google_apis_ps16k"]) == .phone)
        #expect(form(["tag.id": "android-wear"]) == .watch)
        #expect(form(characteristics: ["emulator", "watch"]) == .watch)
        #expect(form(["tag.id": "google-tv"]) == .tv)
        #expect(form(["tag.id": "google-xr"]) == .headset)
        for unknown in [
            ["tag.id": "android-automotive"], ["tag.id": ""], ["hw.device.name": "resizable"], ["hw.lcd.density": ""],
            ["hw.lcd.width": "0"],
        ] {
            #expect(form(unknown) == nil, "\(unknown)")
        }
        #expect(form(characteristics: ["automotive"]) == nil)
    }
}
