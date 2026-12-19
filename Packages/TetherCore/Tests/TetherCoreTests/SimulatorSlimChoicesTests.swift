import Foundation
import Testing
@testable import TetherCore

struct SimulatorSlimChoicesTests {
    @Test func aChoiceIsKeptUntilForgottenAndSeenByEveryReader() throws {
        let suite = "SimulatorSlimChoicesTests-\(UUID().uuidString)"
        let defaults = try #require(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let writer = SimulatorSlimChoices(store: defaults)
        let reader = SimulatorSlimChoices(store: defaults)
        #expect(reader.choice(for: "A") == nil)
        writer.set(true, for: "A")
        writer.set(false, for: "B")
        #expect(reader.choice(for: "A") == true)
        #expect(reader.all == ["A": true, "B": false])
        writer.set(nil, for: "A")
        #expect(reader.all == ["B": false])
        // Kept under the key the Mac app used before, so earlier choices still count.
        #expect(defaults.dictionary(forKey: "SimulatorSlimChoices") as? [String: Bool] == ["B": false])
    }

    @Test func withoutAStoreNothingIsKept() {
        let choices = SimulatorSlimChoices(store: nil)
        choices.set(true, for: "A")
        #expect(choices.choice(for: "A") == nil)
        #expect(choices.all.isEmpty)
    }

    @Test func aBootThatRemembersDecodesAndOlderOptionsDoNot() throws {
        let remembered = BootOptions(slimChoice: true, remembersSlimChoice: true)
        let decoded = try JSONDecoder().decode(BootOptions.self, from: JSONEncoder().encode(remembered))
        #expect(decoded.remembersSlimChoice)
        let older = try JSONDecoder().decode(BootOptions.self, from: Data(#"{"slim":true,"coldBoot":false}"#.utf8))
        #expect(!older.remembersSlimChoice)
    }
}
