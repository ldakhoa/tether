import Foundation
import Testing

@testable import TetherAndroid

/// Where Tether looks for the emulators' virtual devices: the order the emulator itself uses.
struct AndroidAVDHomeOrderTests {
    private let home = URL(filePath: "/nonexistent-home", directoryHint: .isDirectory)

    private func found(_ environment: [String: String]) -> String {
        AndroidSDK.avdHome(environment: environment, home: home).path(percentEncoded: false)
    }

    @Test func theAVDVariableBeatsEveryOtherFolderAndTheFoldersFollowInTheDocumentedOrder() {
        let everything = [
            "ANDROID_AVD_HOME": "/avd", "ANDROID_EMULATOR_HOME": "/emulator", "ANDROID_USER_HOME": "/user",
        ]
        #expect(found(everything) == "/avd/")
        #expect(found(everything.filter { $0.key != "ANDROID_AVD_HOME" }) == "/emulator/avd/")
        #expect(found(["ANDROID_USER_HOME": "/user"]) == "/user/avd/")
        #expect(found([:]) == "/nonexistent-home/.android/avd/")
    }

    @Test func anEmptyVariableIsLeftOutAndTheNextFolderIsUsed() {
        #expect(found(["ANDROID_AVD_HOME": "", "ANDROID_USER_HOME": "/user"]) == "/user/avd/")
        #expect(found(["ANDROID_AVD_HOME": "", "ANDROID_EMULATOR_HOME": "", "ANDROID_USER_HOME": ""])
            == "/nonexistent-home/.android/avd/")
    }
}
