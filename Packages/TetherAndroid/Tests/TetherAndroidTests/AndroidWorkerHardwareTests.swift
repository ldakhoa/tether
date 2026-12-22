import Foundation
import Testing
@testable import TetherAndroid

@Suite struct AndroidWorkerHardwareTests {
    private let image = SystemImage(
        path: "system-images/android-35/google_apis/arm64-v8a/", apiLevel: 35,
        tag: "google_apis", tagDisplay: "Google APIs", abi: "arm64-v8a"
    )

    private func config(_ hardware: AndroidWorkerHardware) -> [String: String] {
        AndroidParsing.properties(AndroidAVDFiles.config(
            name: "Worker", image: image, width: 1080, height: 2400, density: 420, deviceName: "generic",
            hardware: hardware))
    }

    @Test func aRecipeWithoutHardwareKeepsTheDefaultConfig() {
        let plain = AndroidAVDFiles.config(
            name: "Worker", image: image, width: 1080, height: 2400, density: 420, deviceName: "generic")
        let empty = AndroidAVDFiles.config(
            name: "Worker", image: image, width: 1080, height: 2400, density: 420, deviceName: "generic",
            hardware: AndroidWorkerHardware())
        #expect(plain == empty)
        let props = config(AndroidWorkerHardware())
        #expect(props["hw.cpu.ncore"] == "4")
        #expect(props["hw.ramSize"] == "3072")
        #expect(props["hw.gpu.mode"] == "auto")
    }

    @Test func theRecipeHardwareReplacesTheMatchingLinesOnce() {
        let text = AndroidAVDFiles.config(
            name: "Worker", image: image, width: 1080, height: 2400, density: 420, deviceName: "generic",
            hardware: AndroidWorkerHardware(cores: 2, memoryMB: 6144, gpu: "host"))
        let props = AndroidParsing.properties(text)
        #expect(props["hw.cpu.ncore"] == "2")
        #expect(props["hw.ramSize"] == "6144")
        #expect(props["hw.gpu.mode"] == "host")
        #expect(text.components(separatedBy: "\n").filter { $0.hasPrefix("hw.cpu.ncore=") }.count == 1)
    }

    @Test func theArgumentIsReadStrictly() {
        #expect(AndroidWorkerHardware(argument: "cores=4,memory=4096,gpu=host")
            == AndroidWorkerHardware(cores: 4, memoryMB: 4096, gpu: "host"))
        #expect(AndroidWorkerHardware(argument: "gpu=auto") == AndroidWorkerHardware(gpu: "auto"))
        for bad in ["", ",", "cores=+4", "cores=4,memory=", "memory=99999999", "gpu=HOST",
                    String(repeating: "cores=4,", count: 10)] {
            #expect(AndroidWorkerHardware(argument: bad) == nil, "\(bad)")
        }
    }
}
