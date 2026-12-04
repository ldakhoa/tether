import Foundation
import Testing

@testable import TetherCore

struct UserDefaultsEditingTests {
    private let date = Date(timeIntervalSince1970: 1_714_979_289)  // 2024-05-06T07:08:09Z

    @Test func aPropertyListKeepsTheTypeOfEveryValue() throws {
        let plist: [String: Any] = [
            "s": "text", "i": 42, "r": 2.5, "b": true, "d": date, "x": Data([1, 2, 3]),
            "a": ["a", 2], "m": ["k": "v"],
        ]
        let data = try PropertyListSerialization.data(fromPropertyList: plist, format: .xml, options: 0)
        let read = try #require(PropertyListSerialization.propertyList(from: data, format: nil) as? [String: Any])
        let values = read.compactMapValues(DefaultsValue.init(plist:))
        #expect(values["s"] == .string("text"))
        #expect(values["i"] == .integer(42))
        #expect(values["r"] == .real(2.5))
        #expect(values["b"] == .bool(true))
        #expect(values["d"] == .date(date))
        #expect(values["x"] == .data(Data([1, 2, 3])))
        #expect(values["a"] == .array([.string("a"), .integer(2)]))
        #expect(values["m"] == .dictionary(["k": .string("v")]))
    }

    @Test func aBoolIsNotANumberAndAWholeRealIsNotAnInteger() throws {
        let data = try PropertyListSerialization.data(
            fromPropertyList: ["yes": true, "one": 1, "two": 2.0], format: .xml, options: 0)
        let read = try #require(PropertyListSerialization.propertyList(from: data, format: nil) as? [String: Any])
        #expect(DefaultsValue(plist: read["yes"]!) == .bool(true))
        #expect(DefaultsValue(plist: read["one"]!) == .integer(1))
        #expect(DefaultsValue(plist: read["two"]!) == .real(2.0))
    }

    @Test func plistObjectsWriteBackAsTheSameValue() throws {
        let value = DefaultsValue.dictionary([
            "flag": .bool(false), "count": .integer(3), "ratio": .real(1.0), "when": .date(date), "blob": .data(Data("hi".utf8)),
            "list": .array([.string("a"), .dictionary(["n": .integer(1)])]),
        ])
        let data = try PropertyListSerialization.data(fromPropertyList: ["k": value.plistObject], format: .xml, options: 0)
        let read = try #require(PropertyListSerialization.propertyList(from: data, format: nil) as? [String: Any])
        #expect(DefaultsValue(plist: read["k"]!) == value)
    }

    @Test func jsonKeepsDatesDataAndWholeRealsAcrossARoundTrip() throws {
        let value = DefaultsValue.dictionary([
            "when": .date(date), "blob": .data(Data([0xDE, 0xAD])), "whole": .real(2), "count": .integer(2),
            "nested": .array([.bool(true), .string("a\"b/c")]),
        ])
        let text = value.json()
        #expect(text.contains("\"whole\":2.0"))
        #expect(text.contains("\"count\":2,"))
        #expect(text.contains("{\"$date\":\"2024-05-06T07:08:09Z\"}"))
        let object = try JSONSerialization.jsonObject(with: Data(text.utf8))
        #expect(try DefaultsValue(json: object) == value)
    }

    @Test func jsonKeysComeOutSortedSoTheSameValueAlwaysReadsTheSame() {
        let value = DefaultsValue.dictionary(["b": .integer(2), "a": .integer(1)])
        #expect(value.json() == #"{"a":1,"b":2}"#)
        #expect(value.json(pretty: true) == "{\n  \"a\": 1,\n  \"b\": 2\n}")
        #expect(DefaultsValue.array([]).json() == "[]")
        #expect(DefaultsValue.dictionary([:]).json() == "{}")
    }

    @Test func nullAndBadTagsAreRefused() throws {
        #expect(throws: DefaultsJSONProblem.self) { try DefaultsValue(json: NSNull()) }
        #expect(throws: DefaultsJSONProblem.self) { try DefaultsValue(json: [1, NSNull()] as [Any]) }
        #expect(throws: DefaultsJSONProblem.self) { try DefaultsValue(json: ["$date": "yesterday"]) }
        #expect(throws: DefaultsJSONProblem.self) { try DefaultsValue(json: ["$data": "***"]) }
        // An object with other keys next to the tag is an ordinary dictionary.
        #expect(try DefaultsValue(json: ["$date": "x", "other": 1]) == .dictionary(["$date": .string("x"), "other": .integer(1)]))
    }

    @Test func fieldTextIsReadAsTheChosenKind() {
        func parsed(_ text: String, _ kind: DefaultsValue.Kind) -> DefaultsValue? { try? DefaultsValue.parse(text, as: kind).get() }
        #expect(parsed(" hello ", .string) == .string(" hello "))
        #expect(parsed(" 42 ", .integer) == .integer(42))
        #expect(parsed("4.2", .integer) == nil)
        #expect(parsed("4.2", .real) == .real(4.2))
        #expect(parsed("nan", .real) == nil)
        #expect(parsed("YES", .bool) == .bool(true))
        #expect(parsed("0", .bool) == .bool(false))
        #expect(parsed("maybe", .bool) == nil)
        #expect(parsed("2024-05-06T07:08:09Z", .date) == .date(date))
        #expect(parsed("2024-05-06T07:08:09.500Z", .date) != nil)
        #expect(parsed("May 6", .date) == nil)
        #expect(parsed("SGk=", .data) == .data(Data("Hi".utf8)))
        #expect(parsed("not base64!", .data) == nil)
        #expect(parsed("[1, \"a\"]", .array) == .array([.integer(1), .string("a")]))
        #expect(parsed("{\"a\": true}", .array) == nil)
        #expect(parsed("{\"a\": true}", .dictionary) == .dictionary(["a": .bool(true)]))
        #expect(parsed("{\"a\": null}", .dictionary) == nil)
        #expect(parsed("", .array) == nil)
    }

    @Test func editableTextReadsBackAsTheSameValue() throws {
        let values: [DefaultsValue] = [
            .string("a\nb"), .integer(-7), .real(3), .real(0.25), .bool(true), .date(date), .data(Data([9, 8, 7])),
            .array([.integer(1), .real(2)]), .dictionary(["k": .data(Data([1]))]),
        ]
        for value in values {
            #expect(try DefaultsValue.parse(value.editableText, as: value.kind).get() == value)
        }
    }

    @Test func summariesFitInOneLine() {
        #expect(DefaultsValue.string("a\nb").summary == "a⏎b")
        #expect(DefaultsValue.string(String(repeating: "x", count: 500)).summary.count == 121)
        #expect(DefaultsValue.data(Data(count: 1)).summary == "1 byte")
        #expect(DefaultsValue.data(Data(count: 5)).summary == "5 bytes")
        #expect(DefaultsValue.array([.integer(1)]).summary == "1 item")
        #expect(DefaultsValue.dictionary([:]).summary == "0 keys")
        #expect(DefaultsValue.real(2).summary == "2.0")
    }

    @Test func entriesAreSortedLikeAFileListing() {
        let contents = DefaultsDomainContents(
            domain: DefaultsDomain(name: "a", kind: .app),
            entries: ["item10", "item2", "Item1"].map { DefaultsEntry(key: $0, value: .bool(true)) })
        #expect(contents.entries.map(\.key) == ["Item1", "item2", "item10"])
    }

    @Test func userDefaultsAreOneMoreAppActionAndAnUnknownDomainNamesTheKnownOnes() {
        #expect(AppActionKinds.all.contains(.userDefaults))
        #expect(UserDefaultsProblem.unknownDomain(name: "x", known: ["a", "b"]).errorDescription?.contains("a, b") == true)
    }
}
