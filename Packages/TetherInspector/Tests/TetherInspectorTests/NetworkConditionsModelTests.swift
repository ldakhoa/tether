import Foundation
import Testing
import TetherCore
import TetherCoreTesting
import TetherInspector
import TetherInspectorTesting

/// The Network tab's Conditions card: choosing, applying and lifting conditions.
@MainActor
@Suite struct NetworkConditionsModelTests {
    let base = makeFakeSession()
    let service = FakeNetworkCaptureService()

    var deviceID: DeviceID { base.device.id }

    func capturingModel() async throws -> NetworkModel {
        let model = NetworkModel(session: base, service: service)
        await model.startCapture()
        #expect(model.status.isCapturing)
        return model
    }

    @Test func presetsMatchTheCore() {
        let threeG = NetworkConditions.Preset.threeG.conditions
        #expect(threeG == NetworkConditions(label: "3G", latencyMs: 100, downloadKbps: 780, uploadKbps: 330))
        #expect(threeG.summary == "+100 ms · 780 kbit/s down · 330 kbit/s up")
        #expect(NetworkConditions.Preset.lte.conditions.summary == "+50 ms · 20 Mbit/s down · 5 Mbit/s up")
        #expect(NetworkConditions.Preset.veryBad.conditions.failurePercent == 10)
        #expect(NetworkConditions.Preset.offline.conditions.offline)
        #expect(NetworkConditions.Preset.wifi.conditions.isNeutral)
        #expect(NetworkConditions.Preset.allCases.map(\.rawValue) == ["wifi", "lte", "3g", "edge", "very-bad", "offline"])
    }

    @Test func theSwitchAppliesAndLiftsTheChosenPreset() async throws {
        let model = try await capturingModel()
        #expect(!model.conditionsAreOn)
        await model.chooseConditions(.preset(.edge))
        // Choosing while off applies nothing.
        #expect(!service.calls.contains { if case .setConditions = $0 { true } else { false } })

        model.conditionsHostsText = "*.example.com, api.test"
        await model.setConditionsOn(true)
        var expected = NetworkConditions.Preset.edge.conditions
        expected.hosts = ["*.example.com", "api.test"]
        #expect(service.calls.last == .setConditions(deviceID, expected))
        #expect(model.status.conditions == expected)
        #expect(model.conditionsAreOn)

        // Changing the preset while on applies it straight away.
        await model.chooseConditions(.preset(.offline))
        #expect(model.status.conditions?.offline == true)

        await model.setConditionsOn(false)
        #expect(service.calls.last == .setConditions(deviceID, nil))
        #expect(model.status.conditions == nil)
    }

    @Test func customValuesStartFromThePresetAndAreValidated() async throws {
        let model = try await capturingModel()
        await model.chooseConditions(.preset(.threeG))
        await model.chooseConditions(.custom)
        #expect(model.customLatencyText == "100")
        #expect(model.customDownloadText == "780")
        #expect(model.customUploadText == "330")
        #expect(model.customFailureText == "")

        model.customDownloadText = ""
        model.customFailureText = "25"
        #expect(model.draftConditions == NetworkConditions(
            label: "Custom", latencyMs: 100, uploadKbps: 330, failurePercent: 25))

        model.customFailureText = "150"
        #expect(model.draftConditions == nil)
        #expect(model.conditionsValidationMessage == "Failure rate must be 0 to 100 %.")
        let callsBefore = service.calls.count
        await model.setConditionsOn(true)
        #expect(service.calls.count == callsBefore, "invalid values are not sent")
        #expect(!model.conditionsAreOn)

        model.customFailureText = "5"
        await model.setConditionsOn(true)
        #expect(model.status.conditions?.failurePercent == 5)
        // An edit is applied when committed, while on.
        model.customLatencyText = "250"
        await model.commitConditionEdits()
        #expect(model.status.conditions?.latencyMs == 250)
    }

    @Test func conditionsNeedCaptureAndEndWithIt() async throws {
        let model = NetworkModel(session: base, service: service)
        await model.setConditionsOn(true)
        #expect(!model.conditionsAreOn)
        #expect(model.conditionsErrorMessage?.contains("start capture first") == true)
        #expect(!model.canSetConditions)

        await model.startCapture()
        await model.setConditionsOn(true)
        #expect(model.conditionsAreOn)
        #expect(model.conditionsErrorMessage == nil)
        try await service.stopCapture(deviceID: deviceID)
        model.apply(await service.status(for: deviceID))
        #expect(!model.conditionsAreOn)
    }

    @Test func aServiceErrorIsShown() async throws {
        let model = try await capturingModel()
        service.failConditions(with: "Host pattern \"*\" is not valid.")
        await model.setConditionsOn(true)
        #expect(model.conditionsErrorMessage == "Host pattern \"*\" is not valid.")
        #expect(!model.conditionsAreOn)
    }

    @Test func conditionsSetElsewhereShowInTheCard() async throws {
        let model = try await capturingModel()
        let task = Task { await model.run() }
        defer { task.cancel() }
        // As an agent's network_set_conditions would.
        var lte = NetworkConditions.Preset.lte.conditions
        lte.hosts = ["*.example.com"]
        _ = try await service.setConditions(lte, for: deviceID)
        await waitUntil { model.conditionsAreOn }
        #expect(model.conditionsChoice == .preset(.lte))
        #expect(model.conditionsHostsText == "*.example.com")

        let custom = NetworkConditions(label: "Custom", latencyMs: 300, downloadKbps: 64)
        _ = try await service.setConditions(custom, for: deviceID)
        await waitUntil { model.status.conditions == custom }
        #expect(model.conditionsChoice == .custom)
        #expect(model.customLatencyText == "300")
        #expect(model.customDownloadText == "64")
        #expect(model.customUploadText == "")
        #expect(model.conditionsHostsText == "")
    }
}
