import Foundation
import Testing
import TetherCore
import TetherCoreTesting
@testable import Tether

/// Edit… and Duplicate… for an Android emulator: the forms' choices and checks, and the model's
/// calls on fake devices. No emulator is touched.
@MainActor
struct EmulatorEditFormTests {
    private static let settings = EmulatorConfiguration(
        name: "Test Pixel", memoryMB: 2048, cores: 4, storageMB: 6144, bootOption: .quickBoot)

    private static func device(_ id: String, platform: DevicePlatform = .android, state: DeviceState = .shutdown) -> DeviceDescriptor {
        DeviceDescriptor(
            id: DeviceID(id), name: "Test \(id)", kind: platform == .android ? .emulator : .simulator,
            platform: platform, osVersion: "16", modelName: "Model", state: state, backendID: "fake"
        )
    }

    @Test func theEditFormOffersSizesThisMacCanRunAndKeepsTheCurrentOnes() {
        let form = EditEmulatorForm(
            EmulatorConfiguration(name: "Test Pixel", memoryMB: 2560, cores: 12, storageMB: 6144, bootOption: .quickBoot),
            hostCores: 8, hostMemoryMB: 16_384)
        #expect(form.memoryChoices == [1024, 1536, 2048, 2560, 3072, 4096, 6144, 8192])
        #expect(form.coreChoices == Array(1...8) + [12])
        #expect(!form.hasChanges)
        #expect(!form.canSave)
    }

    @Test func theEditFormSavesOnlyAChangeWithAUsableName() {
        var form = EditEmulatorForm(Self.settings, hostCores: 8, hostMemoryMB: 16_384)
        form.configuration.name = "  Test Pixel  "
        #expect(!form.hasChanges)
        form.configuration.name = "   "
        #expect(form.nameProblem == "Enter a name.")
        #expect(!form.canSave)
        form.configuration.name = "Line\nbreak"
        #expect(form.nameProblem != nil)
        form.configuration.name = " Renamed "
        #expect(form.canSave)
        #expect(form.saved.name == "Renamed")
        #expect(!form.changesHardware)

        form.configuration.memoryMB = 4096
        #expect(form.changesHardware)
        form.configuration.bootOption = .coldBoot
        #expect(form.saved == EmulatorConfiguration(
            name: "Renamed", memoryMB: 4096, cores: 4, storageMB: 6144, bootOption: .coldBoot))
    }

    @Test func sizesReadAsPeopleWriteThem() {
        #expect(EditEmulatorForm.sizeLabel(megabytes: 512) == "512 MB")
        // The decimal separator follows the person's region.
        #expect(EditEmulatorForm.sizeLabel(megabytes: 1536) == "\(1.5.formatted()) GB")
        #expect(EditEmulatorForm.sizeLabel(megabytes: 6144) == "6 GB")
    }

    @Test func theDuplicateFormSuggestsAFreeNameAndRefusesATakenAVDID() {
        let source = Self.device("Test_Pixel")
        let existing = [source, Self.device("Test_Pixel_Copy"), Self.device("FAKE-IPAD", platform: .iPadOS)]
        var form = DuplicateDeviceForm(source: source, existing: existing)
        #expect(form.name == "Test Test_Pixel Copy")
        #expect(form.avdID == "Test_Test_Pixel_Copy")
        #expect(form.canDuplicate)

        form.name = "test pixel copy"
        #expect(form.nameProblem?.contains("test_pixel_copy") == true)
        #expect(!form.canDuplicate)
        form.name = "!!!"
        #expect(form.nameProblem != nil)
        form.name = ""
        #expect(form.nameProblem == nil)
        #expect(!form.canDuplicate)

        #expect(DuplicateDeviceForm.suggestedName(for: "Test Pixel", taken: ["test_pixel_copy"], isAndroid: true) == "Test Pixel Copy 2")
    }

    @Test func simulatorCopiesHaveIndependentNamesAndResetSettingsOnErase() {
        let source = Self.device("iPad", platform: .iPadOS)
        var form = DuplicateDeviceForm(source: source, existing: [source, Self.device("iPad Copy", platform: .iPadOS)])
        #expect(form.name == "Test iPad Copy 2")
        #expect(form.avdID == nil)
        form.name = "試験機"
        #expect(form.canDuplicate)
        form.name = "Two\nlines"
        #expect(!form.canDuplicate)
        #expect(WipeDataPrompt.title(for: source.name, simulator: true).contains(source.name))
        #expect(WipeDataPrompt.message(for: source.name, simulator: true).contains("settings reset"))
    }

    @Test func theModelSavesSettingsAndDuplicatesAStoppedEmulator() async throws {
        let backend = FakeBackend(devices: [Self.device("EMU"), Self.device("RUNNING", state: .booted)])
        let model = AppModel(environment: AppEnvironment(
            registry: DeviceRegistry(backends: [backend]), agentServer: FakeAgentServer(), approvals: ApprovalCenter()
        ))
        await model.devices.reload()
        let devices = model.devices

        var settings = try await devices.emulatorConfiguration("EMU")
        settings.cores = 2
        settings.name = "Renamed"
        #expect(await devices.configureEmulator("EMU", settings) == nil)
        #expect(try await devices.emulatorConfiguration("EMU").cores == 2)
        #expect(devices.device("EMU")?.name == "Renamed")
        #expect(await devices.configureEmulator("RUNNING", try await devices.emulatorConfiguration("RUNNING")) != nil)

        #expect(await devices.duplicateDevice("EMU", name: "Copy of EMU") { _ in } == nil)
        #expect(devices.selection == "Copy_of_EMU")
        #expect(devices.device("Copy_of_EMU")?.state == .shutdown)
        #expect(await devices.duplicateDevice("EMU", name: "Copy of EMU") { _ in } != nil)
        #expect(await devices.duplicateDevice("RUNNING", name: "Another") { _ in } != nil)
    }
}
