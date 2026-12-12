import Foundation
import Testing
import TetherCore
import TetherCoreTesting
@testable import TetherInspector
import TetherInspectorTesting

@MainActor
@Suite struct DeviceSettingsModelTests {
    let base = makeFakeSession()
    let devices = FixedAudioDeviceProvider(
        outputs: [AudioDevice(uid: "out-1", name: "Desk Speakers"), AudioDevice(uid: "out-2", name: "Headphones")],
        inputs: [AudioDevice(uid: "in-1", name: "Desk Microphone")]
    )

    @Test func readsTheSettings() async {
        let model = DeviceSettingsModel(session: base, audioDevices: devices)
        await model.refresh()
        #expect(model.state?.appearance == .light)
        #expect(model.state?.contentSize == .large)
        #expect(model.hasLoaded)
    }

    @Test(arguments: [
        DeviceSetting.appearance(.dark),
        .contentSize(.accessibilityLarge),
        .increaseContrast(true),
        .reduceMotion(true),
        .showBorders(true),
        .reduceTransparency(true),
        .voiceOver(true),
        .slowAnimations(true),
        .colorFilter(.deuteranopia),
        .liquidGlass(0.75),
        .volume(0.2),
        .audioOutput(.device(uid: "out-2")),
        .audioInput(.device(uid: "in-1")),
    ])
    func appliesEachSetting(_ setting: DeviceSetting) async throws {
        let model = DeviceSettingsModel(session: base, audioDevices: devices)
        await model.refresh()
        await model.apply(setting)
        #expect(base.events == [.setting(setting)])
        let state = try #require(model.state)
        switch setting {
        case .appearance(let value): #expect(state.appearance == value)
        case .contentSize(let value): #expect(state.contentSize == value)
        case .increaseContrast(let value): #expect(state.increaseContrast == value)
        case .reduceMotion(let value): #expect(state.reduceMotion == value)
        case .showBorders(let value): #expect(state.showBorders == value)
        case .reduceTransparency(let value): #expect(state.reduceTransparency == value)
        case .voiceOver(let value): #expect(state.voiceOver == value)
        case .slowAnimations(let value): #expect(state.slowAnimations == value)
        case .colorFilter(let value): #expect(state.colorFilter == value)
        case .liquidGlass(let value): #expect(state.liquidGlass == value)
        case .volume(let value): #expect(state.volume == value)
        case .audioOutput(let value): #expect(state.audioOutput == value)
        case .audioInput(let value): #expect(state.audioInput == value)
        default: Issue.record("an emulator's setting, tested in emulatorBatteryAndNetworkLink")
        }
        #expect(model.errorMessage == nil)
        #expect(model.applying.isEmpty)
    }

    @Test(arguments: [
        DeviceSetting.appearance(.dark),
        .contentSize(.extraSmall),
        .increaseContrast(true),
        .reduceMotion(true),
        .showBorders(true),
        .reduceTransparency(true),
        .voiceOver(true),
        .slowAnimations(true),
        .colorFilter(.grayscale),
        .liquidGlass(1),
        .volume(0.9),
        .audioOutput(.device(uid: "out-1")),
        .audioInput(.device(uid: "in-1")),
    ])
    func rollsBackWhenTheDeviceRefuses(_ setting: DeviceSetting) async {
        let session = ScriptedSession(base: base)
        session.fail(.apply, message: "Not now.")
        let model = DeviceSettingsModel(session: session, audioDevices: devices)
        await model.refresh()
        let before = model.state
        await model.apply(setting)
        #expect(model.state == before)
        #expect(model.errorMessage == "Not now.")
    }

    /// A fake Android emulator, which has a battery, a network link and a cellular radio.
    private func emulator() -> FakeSession {
        FakeSession(device: DeviceDescriptor(
            id: "00000000-0000-0000-0000-00000000A001", name: "Test Pixel", kind: .emulator, platform: .android,
            osVersion: "15", modelName: "Pixel 9", state: .booted, backendID: "android"
        ))
    }

    @Test(arguments: [
        DeviceSetting.batteryLevel(15),
        .charger(.none),
        .batteryStatus(.discharging),
        .batteryHealth(.overheat),
        .networkSpeed(NetworkSpeed(uploadKbps: 1000, downloadKbps: 500)),
        .networkLatency(NetworkLatency(minimumMilliseconds: 150, maximumMilliseconds: 550)),
        .cellularData(.roaming),
        .cellularVoice(.searching),
        .signalStrength(1),
        .airplaneMode(true),
    ])
    func emulatorBatteryAndNetworkLink(_ setting: DeviceSetting) async throws {
        let session = emulator()
        let model = DeviceSettingsModel(session: session, audioDevices: devices)
        await model.refresh()
        #expect(model.availableBatteryFields == [.batteryLevel, .charger, .batteryStatus, .batteryHealth])
        #expect(model.availableNetworkLinkFields == [.networkSpeed, .networkLatency])
        #expect(model.availableCellularFields == [.cellularData, .cellularVoice, .signalStrength])
        #expect(model.availableConnectionFields == [.airplaneMode])
        await model.apply(setting)
        #expect(session.events == [.setting(setting)])
        #expect(model.state == (try await session.settings()))
        #expect(model.errorMessage == nil)
    }

    @Test func aSimulatorHasNoBatteryOrNetworkLinkCards() async {
        let model = DeviceSettingsModel(session: base, audioDevices: devices)
        await model.refresh()
        #expect(model.availableBatteryFields.isEmpty)
        #expect(model.availableNetworkLinkFields.isEmpty)
        #expect(model.availableCellularFields.isEmpty)
        #expect(!model.canChange(.airplaneMode))
        let support = await base.settingsSupport()
        #expect(support.reason(for: .networkSpeed) == DeviceSettingsSupport.noEmulatedBatteryReason)
    }

    @Test func aNewSignalStrengthIsReadAgainOnceTheDeviceHasHadTimeToShowIt() async throws {
        let session = emulator()
        let model = DeviceSettingsModel(session: session, audioDevices: devices)
        model.signalCheckDelay = .milliseconds(20)
        await model.refresh()
        await model.apply(.signalStrength(0))
        #expect(model.state?.signalStrength == 0)
        // The device drifts back to full strength on its own.
        try await session.apply(.signalStrength(4))
        let deadline = ContinuousClock.now + .seconds(5)
        while model.state?.signalStrength != 4, ContinuousClock.now < deadline {
            try await Task.sleep(for: .milliseconds(10))
        }
        #expect(model.state?.signalStrength == 4)
        #expect(DeviceSettingsModel.signalTitle(0) == "0 (None)")
        #expect(DeviceSettingsModel.signalTitle(4) == "4 (Great)")
        #expect(CellularState.allCases.map(DeviceSettingsModel.title(for:)) == ["Home", "Roaming", "Searching", "Denied", "Off"])
    }

    @Test func customNetworkValuesAreCheckedBeforeTheyAreSent() async {
        let model = DeviceSettingsModel(session: emulator(), audioDevices: devices)
        await model.refresh()
        model.fillNetworkLink()
        #expect(model.uploadKbpsText == "0")
        #expect(model.enteredNetworkSpeed == .unlimited)
        model.uploadKbpsText = "0.5"
        #expect(model.enteredNetworkSpeed == nil)
        #expect(model.networkSpeedValidationMessage?.hasPrefix("Each speed is 0 (no limit) or 1 to ") == true)
        model.uploadKbpsText = "1000"
        model.downloadKbpsText = "12.5"
        #expect(model.enteredNetworkSpeed == NetworkSpeed(uploadKbps: 1000, downloadKbps: 12.5))

        model.minimumLatencyText = "300"
        model.maximumLatencyText = "100"
        #expect(model.enteredNetworkLatency == nil)
        #expect(model.networkLatencyValidationMessage != nil)
        model.minimumLatencyText = "100"
        model.maximumLatencyText = "300"
        #expect(model.enteredNetworkLatency == NetworkLatency(minimumMilliseconds: 100, maximumMilliseconds: 300))

        #expect(DeviceSettingsModel.title(for: NetworkSpeed.unlimited) == "No Limit")
        #expect(DeviceSettingsModel.title(for: NetworkSpeed(uploadKbps: 473.6, downloadKbps: 473.6)) == "EDGE")
        #expect(DeviceSettingsModel.title(for: NetworkSpeed(uploadKbps: 1000, downloadKbps: 0)) == "1000 ↑ ∞ ↓ kbps")
        #expect(DeviceSettingsModel.title(for: NetworkLatency(minimumMilliseconds: 100, maximumMilliseconds: 300)) == "100–300 ms")
        #expect(DeviceSettingsModel.title(for: NetworkLatency.none) == "None")
    }

    @Test func showsTheChangeWhileItIsApplied() async {
        let session = ScriptedSession(base: base)
        session.delay(.apply, by: .milliseconds(200))
        let model = DeviceSettingsModel(session: session, audioDevices: devices)
        await model.refresh()
        let task = Task { await model.apply(.appearance(.dark)) }
        await waitUntil { model.applying.contains(.appearance) }
        #expect(model.state?.appearance == .dark)
        await task.value
        #expect(model.applying.isEmpty)
    }

    @Test func rapidTextSizeChangesKeepTheLastSelectionWhileAWriteIsInFlight() async {
        let session = ScriptedSession(base: base)
        session.delay(.apply, by: .milliseconds(200))
        let model = DeviceSettingsModel(session: session, audioDevices: devices)
        await model.refresh()

        let first = Task { await model.apply(.contentSize(.extraSmall)) }
        await waitUntil { session.applyCallCount == 1 }
        let second = Task { await model.apply(.contentSize(.accessibilityLarge)) }
        await waitUntil { model.state?.contentSize == .accessibilityLarge }
        let last = Task { await model.apply(.contentSize(.large)) }
        await waitUntil { model.state?.contentSize == .large }
        await model.refresh()

        await first.value
        await second.value
        await last.value
        #expect(base.events == [.setting(.contentSize(.extraSmall)), .setting(.contentSize(.large))])
        #expect(model.state?.contentSize == .large)
        #expect(model.applying.isEmpty)
    }

    @Test func doesNotApplySettingsTheDeviceCannotChange() async {
        let session = ScriptedSession(base: base)
        session.hideSettings([.contentSize])
        let model = DeviceSettingsModel(session: session, audioDevices: devices)
        await model.refresh()
        #expect(model.state?.contentSize == nil)
        await model.apply(.contentSize(.small))
        #expect(base.events.isEmpty)
        #expect(model.state?.contentSize == nil)
    }

    @Test func everyFieldCanBeHiddenAndThenCannotChange() async {
        let session = ScriptedSession(base: base)
        session.hideSettings(Set(DeviceSettingsModel.SettingField.allCases))
        let model = DeviceSettingsModel(session: session, audioDevices: devices)
        await model.refresh()
        for field in DeviceSettingsModel.SettingField.allCases {
            #expect(!model.canChange(field), "\(field)")
        }
        await model.apply(.voiceOver(true))
        await model.apply(.volume(0.1))
        #expect(base.events.isEmpty)
    }

    @Test func listsTheMacsAudioDevices() async {
        let model = DeviceSettingsModel(session: base, audioDevices: devices)
        await model.refresh()
        #expect(model.outputDevices.map(\.name) == ["Desk Speakers", "Headphones"])
        #expect(model.inputDevices.map(\.uid) == ["in-1"])
        #expect(model.state?.audioOutput == .system)
    }

    @Test func clampsSliderValues() async {
        let model = DeviceSettingsModel(session: base, audioDevices: devices)
        await model.refresh()
        await model.apply(.volume(1.4))
        #expect(model.state?.volume == 1)
    }

    @Test func summarisesTheLocation() async throws {
        let model = DeviceSettingsModel(session: base, audioDevices: devices)
        await model.refresh()
        #expect(model.locationSummary == "None")
        await model.setLocation(LocationPreset.all[2])
        #expect(model.locationSummary == "London")
        model.latitudeText = "10.5"
        model.longitudeText = "20.25"
        await model.setLocation()
        #expect(model.locationSummary == "Custom")
        let points = [GeoLocation(latitude: 1, longitude: 1), GeoLocation(latitude: 1.001, longitude: 1)]
        await model.playRoute(points, speedKilometresPerHour: 5, name: "Walk.gpx")
        #expect(model.locationSummary == "Walk.gpx")
        await model.clearLocation()
        #expect(model.locationSummary == "None")
    }

    @Test func doesNotApplyAnUnchangedValue() async {
        let model = DeviceSettingsModel(session: base, audioDevices: devices)
        await model.refresh()
        await model.apply(.appearance(.light))
        #expect(base.events.isEmpty)
    }

    // MARK: Location

    @Test func validatesCoordinates() {
        let model = DeviceSettingsModel(session: base, audioDevices: devices)
        #expect(model.locationValidationMessage == nil)
        #expect(model.enteredLocation == nil)

        model.latitudeText = "91"
        model.longitudeText = "0"
        #expect(model.latitudeError == .outOfRange)
        #expect(model.locationValidationMessage == "The latitude must be between −90 and 90.")

        model.latitudeText = "abc"
        #expect(model.latitudeError == .notANumber)

        model.latitudeText = "-33.8568"
        model.longitudeText = "180.5"
        #expect(model.longitudeError == .outOfRange)
        #expect(model.enteredLocation == nil)

        model.longitudeText = ""
        #expect(model.longitudeError == .empty)
        #expect(model.locationValidationMessage == "Enter a longitude.")

        model.longitudeText = "151,2153"
        #expect(model.locationValidationMessage == nil)
        #expect(model.enteredLocation == GeoLocation(latitude: -33.8568, longitude: 151.2153))

        model.latitudeText = "−90"
        #expect(model.enteredLocation?.latitude == -90)
    }

    @Test func setsAndClearsTheLocation() async {
        let model = DeviceSettingsModel(session: base, audioDevices: devices)
        await model.refresh()
        model.latitudeText = "48.8584"
        model.longitudeText = "2.2945"
        await model.setLocation()
        let paris = GeoLocation(latitude: 48.8584, longitude: 2.2945)
        #expect(base.events == [.location(paris)])
        #expect(model.state?.simulatedLocation == paris)
        await model.clearLocation()
        #expect(base.events.last == .location(nil))
        #expect(model.state?.simulatedLocation == nil)
    }

    @Test func doesNotSendAnInvalidLocation() async {
        let model = DeviceSettingsModel(session: base, audioDevices: devices)
        model.latitudeText = "100"
        model.longitudeText = "0"
        await model.setLocation()
        #expect(base.events.isEmpty)
    }

    @Test func presetsFillTheFieldsAndSetTheLocation() async {
        let model = DeviceSettingsModel(session: base, audioDevices: devices)
        let tokyo = try! #require(LocationPreset.all.first { $0.name == "Tokyo" })
        await model.setLocation(tokyo)
        #expect(base.events == [.location(tokyo.location)])
        #expect(model.latitudeText == "35.6812")
        #expect(model.longitudeText == "139.7671")
        #expect(LocationPreset.all.allSatisfy { $0.location.isValid })
    }

    @Test func showsALocationError() async {
        let session = ScriptedSession(base: base)
        session.fail(.setSimulatedLocation, message: "Location services are off.")
        let model = DeviceSettingsModel(session: session, audioDevices: devices)
        model.latitudeText = "1"
        model.longitudeText = "2"
        await model.setLocation()
        #expect(model.errorMessage == "Location services are off.")
    }

    @Test func validatesTheRouteSpeed() {
        let model = DeviceSettingsModel(session: base, audioDevices: devices)
        #expect(model.speedKilometresPerHour == 5)
        model.speedText = "0"
        #expect(model.speedKilometresPerHour == nil)
        #expect(model.speedValidationMessage != nil)
        model.useSpeed(.driving)
        #expect(model.speedText == "50")
        #expect(model.speedKilometresPerHour == 50)
    }

    @Test func playsAGPXFileAtTheChosenSpeed() async throws {
        let folder = try makeTemporaryFolder()
        defer { try? FileManager.default.removeItem(at: folder) }
        let file = folder.appending(path: "Walk.gpx")
        try Data(GPXFixtures.track.utf8).write(to: file)
        let model = DeviceSettingsModel(session: base, audioDevices: devices)
        model.useSpeed(.cycling)
        await model.playGPX(at: file)
        let expected = [
            GeoLocation(latitude: 37.3349, longitude: -122.009),
            GeoLocation(latitude: 37.3352, longitude: -122.0085),
            GeoLocation(latitude: 37.3356, longitude: -122.0081),
        ]
        #expect(base.events == [.route(expected, speed: 5)])
        #expect(model.routeStatus == "Playing Walk.gpx: 3 points at 18 km/h")
        #expect(model.errorMessage == nil)
    }

    @Test func showsWhyAGPXFileCannotBePlayed() async throws {
        let folder = try makeTemporaryFolder()
        defer { try? FileManager.default.removeItem(at: folder) }
        let file = folder.appending(path: "Broken.gpx")
        try Data("not xml at all".utf8).write(to: file)
        let model = DeviceSettingsModel(session: base, audioDevices: devices)
        await model.playGPX(at: file)
        #expect(base.events.isEmpty)
        #expect(model.errorMessage?.hasPrefix("Couldn’t read Broken.gpx") == true)
    }

    @Test func capabilitiesDecideWhatIsShown() {
        let none = DeviceSettingsModel(session: ScriptedSession(base: base, capabilities: [.display]))
        #expect(!none.isSupported)
        let locationOnly = DeviceSettingsModel(session: ScriptedSession(base: base, capabilities: [.location]))
        #expect(locationOnly.isSupported)
        #expect(!locationOnly.supportsSettings)
        #expect(locationOnly.supportsLocation)
    }

    @Test func everyTextSizeHasAName() {
        let names = ContentSize.allCases.map(\.title)
        #expect(Set(names).count == ContentSize.allCases.count)
    }
}

enum GPXFixtures {
    static let track = """
        <?xml version="1.0" encoding="UTF-8"?>
        <gpx version="1.1" creator="Tests" xmlns="http://www.topografix.com/GPX/1/1">
          <rte><rtept lat="1" lon="1"/></rte>
          <trk><name>Walk</name><trkseg>
            <trkpt lat="37.3349" lon="-122.009"><ele>20</ele></trkpt>
            <trkpt lat="37.3352" lon="-122.0085"/>
          </trkseg><trkseg>
            <trkpt lat=" 37.3356 " lon="-122.0081"/>
          </trkseg></trk>
        </gpx>
        """

    static let route = """
        <?xml version="1.0"?>
        <gpx version="1.1" creator="Tests">
          <wpt lat="10" lon="10"/>
          <rte>
            <rtept lat="51.5072" lon="-0.1276"/>
            <rtept lat="48.8584" lon="2.2945"/>
          </rte>
        </gpx>
        """
}

@Suite struct GPXParserTests {
    @Test func readsTrackPointsAcrossSegmentsAndPrefersThemToRoutes() throws {
        let points = try GPXParser.points(in: Data(GPXFixtures.track.utf8))
        #expect(points == [
            GeoLocation(latitude: 37.3349, longitude: -122.009),
            GeoLocation(latitude: 37.3352, longitude: -122.0085),
            GeoLocation(latitude: 37.3356, longitude: -122.0081),
        ])
    }

    @Test func readsRoutePointsWhenThereIsNoTrack() throws {
        let points = try GPXParser.points(in: Data(GPXFixtures.route.utf8))
        #expect(points == [
            GeoLocation(latitude: 51.5072, longitude: -0.1276),
            GeoLocation(latitude: 48.8584, longitude: 2.2945),
        ])
    }

    @Test func rejectsAFileThatIsNotXML() {
        #expect(throws: GPXParser.Failure.self) {
            try GPXParser.points(in: Data("{\"lat\": 1}".utf8))
        }
    }

    @Test func rejectsXMLThatIsNotGPX() {
        #expect(throws: GPXParser.Failure.notGPX("no <gpx> element")) {
            try GPXParser.points(in: Data("<kml><trkpt lat=\"1\" lon=\"2\"/></kml>".utf8))
        }
    }

    @Test func rejectsAFileWithoutPoints() {
        #expect(throws: GPXParser.Failure.noPoints) {
            try GPXParser.points(in: Data("<gpx><wpt lat=\"1\" lon=\"2\"/></gpx>".utf8))
        }
    }

    @Test func rejectsAPointOutOfRange() {
        let xml = "<gpx>\n<trk><trkseg>\n<trkpt lat=\"1\" lon=\"2\"/>\n<trkpt lat=\"95\" lon=\"2\"/></trkseg></trk></gpx>"
        #expect(throws: GPXParser.Failure.invalidPoint(line: 4)) {
            try GPXParser.points(in: Data(xml.utf8))
        }
    }

    @Test func rejectsAPointWithoutCoordinates() {
        #expect(throws: GPXParser.Failure.self) {
            try GPXParser.points(in: Data("<gpx><rte><rtept lat=\"1\"/></rte></gpx>".utf8))
        }
    }
}
