import Foundation
import Testing
import TetherSimulatorBridge

/// When a touch goes out after the input connection was opened, in seconds on a made-up clock.
struct InputPacerTests {
    private let settle = 0.1

    private func opened(at time: TimeInterval) -> TSBInputPacer {
        let pacer = TSBInputPacer(settleInterval: settle)
        pacer.connectionOpened(at: time)
        return pacer
    }

    private func milliseconds(_ seconds: TimeInterval) -> Int { Int((seconds * 1000).rounded()) }

    /// The frames of a stroke that arrives at `arrivals`, as the client queues them: a frame waits
    /// behind the ones that have not gone out when it arrives. In milliseconds.
    private func live(_ arrivals: [Int], landing: Set<Int> = [0], on pacer: TSBInputPacer, from start: TimeInterval) -> [Int] {
        var lastDue: TimeInterval = 0
        return arrivals.enumerated().map { index, offset in
            let arrival = start + Double(offset) / 1000
            if lastDue <= arrival { lastDue = 0 }
            lastDue = pacer.dueForLiveFrame(at: arrival, landing: landing.contains(index), after: lastDue)
            return milliseconds(lastDue - start)
        }
    }

    @Test func aFingerWaitsForTheDevicesOfANewConnection() {
        let pacer = opened(at: 50)
        #expect(milliseconds(pacer.dueForInput(at: 50, landing: true, after: 0) - 50) == 100)
        // Opened ahead: only what is left of the wait.
        #expect(milliseconds(pacer.dueForInput(at: 50.07, landing: true, after: 0) - 50) == 100)
        #expect(milliseconds(pacer.dueForInput(at: 50.3, landing: true, after: 0) - 50) == 300)
    }

    @Test func onlyALandingFingerWaits() {
        let pacer = opened(at: 50)
        #expect(pacer.dueForInput(at: 50.01, landing: false, after: 0) == 50.01)
        // But nothing overtakes a finger that is waiting.
        #expect(pacer.dueForInput(at: 50.01, landing: false, after: 50.1) == 50.1)
    }

    @Test func aGuestWithoutAPointingDeviceNeedsNoWait() {
        let pacer = TSBInputPacer(settleInterval: 0)
        pacer.connectionOpened(at: 50)
        #expect(pacer.dueForInput(at: 50, landing: true, after: 0) == 50)
        #expect(live([0, 16, 32], on: pacer, from: 50) == [0, 16, 32])
    }

    @Test func aFlickThatHadToWaitKeepsItsTiming() {
        #expect(live([0, 16, 32, 48, 64], on: opened(at: 50), from: 50) == [100, 116, 132, 148, 164])
    }

    @Test func aFlickOnAnOpenConnectionIsNotHeldBack() {
        #expect(live([0, 16, 32, 48], on: opened(at: 49), from: 50) == [0, 16, 32, 48])
    }

    @Test func aSecondTapStaysApartFromTheFirst() {
        #expect(live([0, 40, 90, 130], landing: [0, 2], on: opened(at: 50), from: 50) == [100, 140, 190, 230])
        // A slower double tap catches up while the finger is lifted, but keeps 50 ms of that.
        #expect(live([0, 60, 150, 210], landing: [0, 2], on: opened(at: 50), from: 50) == [100, 160, 210, 270])
        // Much later there is nothing left to wait for.
        #expect(live([0, 60, 600, 660], landing: [0, 2], on: opened(at: 50), from: 50) == [100, 160, 600, 660])
    }

    @Test func aLongDragCatchesUpWithoutChangingOrder() {
        let arrivals = Array(stride(from: 0, through: 2000, by: 16))
        let sent = live(arrivals, on: opened(at: 50), from: 50)
        #expect(sent == sent.sorted())
        #expect(sent.last == arrivals.last)
        // Never faster than a tenth above the speed it was drawn at, rounding aside.
        #expect(zip(sent, sent.dropFirst()).allSatisfy { $1 - $0 >= 13 })
    }

    /// iOS takes a finger that stays half a second for a long press. One held a little longer than
    /// that must not become a tap because it had to wait before it landed.
    @Test(arguments: [510, 560, 600]) func aFingerThatHadToWaitIsHeldAsLongAsItWas(held: Int) {
        let still = live([0, held], on: opened(at: 50), from: 50)
        #expect(still[1] - still[0] >= held - 5)
        // A hand on a mouse is never quite still.
        let jittery = live(Array(stride(from: 0, to: held, by: 90)) + [held], on: opened(at: 50), from: 50)
        #expect(jittery[jittery.count - 1] - jittery[0] >= held - 10)
    }

    @Test func aRestInADragStaysAsLongAsItWas() {
        #expect(live([0, 16, 32, 400, 416], on: opened(at: 50), from: 50) == [100, 116, 132, 500, 516])
        let long = live([0, 16, 1500, 1516], on: opened(at: 50), from: 50)
        #expect(long[2] - long[1] >= 1475)
    }

    @Test func onlyIOS27AndLaterSimulatorsNeedTheWait() {
        let phone = "com.apple.platform.iphonesimulator"
        #expect(TSBInputSettleInterval(phone, "26.3") == 0)
        #expect(TSBInputSettleInterval(phone, "27.0") > 0)
        #expect(TSBInputSettleInterval(phone, "28.1") > 0)
        #expect(TSBInputSettleInterval("com.apple.platform.watchsimulator", "27.0") == 0)
        #expect(TSBInputSettleInterval(nil, nil) == 0)
    }

    /// `dispatch_after` comes 6 to 9 ms late here, which sends some frames of a drag out together.
    @Test func waitingInputGoesOutOnTime() async {
        let queue = DispatchQueue(label: "InputPacerTests", qos: .userInteractive)
        let clock = ContinuousClock()
        var late: [Duration] = []
        for _ in 0..<15 {
            let due = clock.now + .milliseconds(100)
            await withCheckedContinuation { done in TSBDispatchPrecisely(0.1, queue) { done.resume() } }
            late.append(clock.now - due)
        }
        // real-time: A test clock would hide timer coalescing. The median filters out brief stalls.
        #expect(late.sorted()[7] < .milliseconds(4))
    }
}
