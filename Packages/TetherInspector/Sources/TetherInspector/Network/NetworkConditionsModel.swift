import Foundation
import TetherCore

extension NetworkModel {
    /// What the Conditions card's pop-up has chosen.
    public enum ConditionsChoice: Hashable, Sendable {
        case preset(NetworkConditions.Preset)
        case custom

        public var title: String {
            switch self {
            case .preset(let preset): preset.title
            case .custom: "Custom"
            }
        }
    }

    /// True while conditions slow or fail the device's traffic.
    public var conditionsAreOn: Bool { status.conditions != nil }

    /// The card can be used only while capturing: conditions apply to traffic through the proxy.
    public var canSetConditions: Bool { status.isCapturing && !isApplyingConditions }

    /// What the card would apply now, or nil when a custom value is not valid
    /// (`conditionsValidationMessage` says which).
    public var draftConditions: NetworkConditions? {
        let hosts = Self.hostPatterns(conditionsHostsText)
        switch conditionsChoice {
        case .preset(let preset):
            var conditions = preset.conditions
            conditions.hosts = hosts
            return conditions
        case .custom:
            guard let latency = Self.number(customLatencyText, max: 60_000),
                  let download = Self.number(customDownloadText, max: 10_000_000),
                  let upload = Self.number(customUploadText, max: 10_000_000),
                  let failure = Self.number(customFailureText, max: 100)
            else { return nil }
            return NetworkConditions(
                label: "Custom", latencyMs: latency, downloadKbps: download == 0 ? nil : download,
                uploadKbps: upload == 0 ? nil : upload, failurePercent: UInt8(failure), hosts: hosts)
        }
    }

    /// Says which custom value is out of range; nil when they are all fine.
    public var conditionsValidationMessage: String? {
        guard conditionsChoice == .custom else { return nil }
        if Self.number(customLatencyText, max: 60_000) == nil { return "Latency must be 0 to 60000 ms." }
        if Self.number(customDownloadText, max: 10_000_000) == nil
            || Self.number(customUploadText, max: 10_000_000) == nil
        {
            return "Bandwidth must be a whole number of kbit/s; leave it empty for no limit."
        }
        if Self.number(customFailureText, max: 100) == nil { return "Failure rate must be 0 to 100 %." }
        return nil
    }

    /// Turns conditions on with the draft, or lifts them.
    /// Does nothing when turning on with invalid custom values: the validation message says why.
    public func setConditionsOn(_ on: Bool) async {
        if on {
            guard let draft = draftConditions else { return }
            await applyConditions(draft)
        } else {
            await applyConditions(nil)
        }
    }

    /// Chooses a preset or custom values, and applies the choice when conditions are on.
    public func chooseConditions(_ choice: ConditionsChoice) async {
        if choice == .custom, case .preset(let preset) = conditionsChoice {
            fillCustomFields(from: status.conditions ?? preset.conditions)
        }
        conditionsChoice = choice
        await commitConditionEdits()
    }

    /// Applies edited custom values or hosts when conditions are on and the values are valid.
    public func commitConditionEdits() async {
        guard conditionsAreOn, let draft = draftConditions else { return }
        await applyConditions(draft)
    }

    private func applyConditions(_ conditions: NetworkConditions?) async {
        guard !isApplyingConditions else { return }
        isApplyingConditions = true
        conditionsErrorMessage = nil
        defer { isApplyingConditions = false }
        do {
            apply(try await service.setConditions(conditions, for: deviceID))
        } catch is CancellationError {
        } catch {
            conditionsErrorMessage = describe(error)
        }
    }

    /// Shows conditions set elsewhere (an agent's `network_set_conditions`) in the card.
    func syncConditionsDraft(with conditions: NetworkConditions?) {
        guard let conditions, conditions != draftConditions else { return }
        conditionsHostsText = conditions.hosts.joined(separator: ", ")
        var bare = conditions
        bare.hosts = []
        if let preset = NetworkConditions.Preset.allCases.first(where: { $0.conditions == bare }) {
            conditionsChoice = .preset(preset)
        } else {
            conditionsChoice = .custom
            fillCustomFields(from: conditions)
        }
    }

    private func fillCustomFields(from conditions: NetworkConditions) {
        customLatencyText = conditions.latencyMs == 0 ? "" : String(conditions.latencyMs)
        customDownloadText = conditions.downloadKbps.map(String.init) ?? ""
        customUploadText = conditions.uploadKbps.map(String.init) ?? ""
        customFailureText = conditions.failurePercent == 0 ? "" : String(conditions.failurePercent)
    }

    /// A whole number from 0 to `max`; empty reads as 0. Nil otherwise.
    static func number(_ text: String, max: UInt32) -> UInt32? {
        let trimmed = text.trimmingCharacters(in: .whitespaces)
        if trimmed.isEmpty { return 0 }
        guard let value = UInt32(trimmed), value <= max else { return nil }
        return value
    }

    /// "*.example.com, api.test" as patterns; the proxy checks their form.
    static func hostPatterns(_ text: String) -> [String] {
        text.split(whereSeparator: { $0 == "," || $0.isWhitespace }).map(String.init)
    }
}
