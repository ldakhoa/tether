import Testing
import TetherSimulatorBridge

/// When the simulator input connection may be closed after input goes quiet.
struct InputHoldTests {
    @Test func nothingHeldCanBeReleased() {
        #expect(TSBInputHold().canRelease)
    }

    @Test func aFingerDownKeepsTheConnection() {
        let hold = TSBInputHold()
        hold.contactDown = true
        #expect(!hold.canRelease)
        hold.contactDown = false
        #expect(hold.canRelease)
    }

    @Test func everyKeyDownMustComeUpFirst() {
        let hold = TSBInputHold()
        let shift: UInt64 = 0x07 << 32 | 0xE1
        let volumeUp: UInt64 = 0x0C << 32 | 0xE9
        hold.noteKey(shift, down: true)
        hold.noteKey(volumeUp, down: true)
        hold.noteKey(shift, down: true)  // a repeat is still one key
        hold.noteKey(shift, down: false)
        #expect(!hold.canRelease)
        hold.noteKey(volumeUp, down: false)
        #expect(hold.canRelease)
    }

    @Test func aKeyLiftedThatWasNeverDownChangesNothing() {
        let hold = TSBInputHold()
        hold.noteKey(0x07 << 32 | 0x04, down: false)
        #expect(hold.canRelease)
    }

    @Test func aDroppedConnectionForgetsWhatWasHeld() {
        let hold = TSBInputHold()
        hold.contactDown = true
        hold.noteKey(0x07 << 32 | 0xE1, down: true)
        hold.forgetHeldInput()
        #expect(hold.canRelease)
    }

    @Test func aFoldableSensorPinsTheConnection() {
        let hold = TSBInputHold()
        hold.pin()
        #expect(hold.pinned)
        #expect(!hold.canRelease)
        hold.forgetHeldInput()
        #expect(!hold.canRelease)
    }
}
