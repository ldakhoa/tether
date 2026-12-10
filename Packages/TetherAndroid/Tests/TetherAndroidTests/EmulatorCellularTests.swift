import Testing
import TetherCore

@testable import TetherAndroid

/// The emulator's cellular radio: the console's `gsm` commands, and the strength the device
/// reports, from what an API 35 emulator printed.
struct EmulatorCellularTests {
    @Test func cellularSettingsBecomeGsmCommands() {
        #expect(EmulatorConsoleCommands.cellular(.cellularData(.roaming)) == "gsm data roaming")
        #expect(EmulatorConsoleCommands.cellular(.cellularVoice(.off)) == "gsm voice off")
        #expect(EmulatorConsoleCommands.cellular(.signalStrength(2)) == "gsm signal-profile 2")
        // The level is kept within 0...4 before it is sent.
        #expect(EmulatorConsoleCommands.cellular(.signalStrength(9)) == "gsm signal-profile 4")
        #expect(EmulatorConsoleCommands.cellular(.signalStrength(-1)) == "gsm signal-profile 0")
        #expect(EmulatorConsoleCommands.cellular(.volume(1)) == nil)
        for state in CellularState.allCases {
            #expect(EmulatorConsoleCommands.cellular(.cellularData(state)) == "gsm data \(state.rawValue)")
        }
    }

    @Test func gsmStatusNamesEachStateAndCallsUnregisteredOff() {
        let status = EmulatorConsoleCommands.cellularStatus("""
            gsm voice state: roaming
            gsm data state:  unregistered
            """)
        #expect(status.voice == .roaming)
        #expect(status.data == .off)
        for state in [CellularState.home, .searching, .denied] {
            #expect(EmulatorConsoleCommands.cellularStatus("gsm data state:  \(state.rawValue)").data == state)
        }
        let unknown = EmulatorConsoleCommands.cellularStatus("gsm voice state: unknown")
        #expect(unknown.voice == nil)
        #expect(unknown.data == nil)
    }

    /// The registry's line, with the technologies that report nothing cut short.
    private func registryLine(wcdma: Int, lte: Int, primary: String?) -> String {
        let end = primary.map { ",primary=\($0)}" } ?? "}"
        return "    mSignalStrength=SignalStrength:{mCdma=CellSignalStrengthCdma: cdmaDbm=2147483647 level=0,"
            + "mGsm=CellSignalStrengthGsm: rssi=2147483647 ber=2147483647 mTa=2147483647 mLevel=0,"
            + "mWcdma=CellSignalStrengthWcdma: ss=-81 ber=2147483647 rscp=2147483647 ecno=2147483647 level=\(wcdma),"
            + "mLte=CellSignalStrengthLte: rssi=2147483647 level=\(lte) parametersUseForLevel=0,"
            + "mNr=CellSignalStrengthNr:{ csiRsrp = 2147483647 csiCqiReport = [] level = 0 parametersUseForLevel = 0 }\(end)\n"
    }

    @Test func theSignalLevelIsThePrimaryTechnologyS() {
        #expect(AndroidParsing.signalLevel(registryLine(wcdma: 3, lte: 0, primary: "CellSignalStrengthWcdma")) == 3)
        #expect(AndroidParsing.signalLevel(registryLine(wcdma: 3, lte: 1, primary: "CellSignalStrengthLte")) == 1)
        #expect(AndroidParsing.signalLevel(registryLine(wcdma: 4, lte: 4, primary: "CellSignalStrengthGsm")) == 0)
        #expect(AndroidParsing.signalLevel(registryLine(wcdma: 4, lte: 4, primary: "CellSignalStrengthNr")) == 0)
        // Without a primary, the strongest technology.
        #expect(AndroidParsing.signalLevel(registryLine(wcdma: 2, lte: 1, primary: nil)) == 2)
    }

    @Test func aRegistryWithoutLevelsHasNoSignalLevel() {
        #expect(AndroidParsing.signalLevel("") == nil)
        #expect(AndroidParsing.signalLevel("    mSignalStrength=SignalStrength: 99 0 -120 -160 -120 -1 -1 99 2147483647") == nil)
    }
}
