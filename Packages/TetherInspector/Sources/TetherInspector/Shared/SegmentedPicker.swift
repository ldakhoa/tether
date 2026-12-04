import AppKit
import SwiftUI

/// The system segmented control, small, with each segment as wide as its title.
///
/// SwiftUI's segmented `Picker` makes every segment as wide as the widest title and will not
/// shrink below that, so four titles such as "Crashes", "Spins", "Logs" and "Diagnostics" ask
/// for 326 points: wider than the inspector's column, which then lays the whole tab out wider
/// and cuts it on both sides. This control asks for the sum of its titles (about 240 points for
/// those four) and takes whatever width it is given.
struct SegmentedPicker<Value: Hashable>: NSViewRepresentable {
    let label: String
    let values: [Value]
    let title: (Value) -> String
    @Binding var selection: Value

    init(_ label: String, values: [Value], selection: Binding<Value>, title: @escaping (Value) -> String) {
        self.label = label
        self.values = values
        self.title = title
        self._selection = selection
    }

    func makeNSView(context: Context) -> NSSegmentedControl {
        let control = NSSegmentedControl(
            labels: values.map(title), trackingMode: .selectOne,
            target: context.coordinator, action: #selector(Coordinator.changed(_:))
        )
        control.controlSize = .small
        control.font = .systemFont(ofSize: NSFont.systemFontSize(for: .small))
        control.segmentDistribution = .fillProportionally
        control.setContentHuggingPriority(.defaultLow, for: .horizontal)
        control.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        control.setAccessibilityLabel(label)
        return control
    }

    func updateNSView(_ control: NSSegmentedControl, context: Context) {
        context.coordinator.parent = self
        let titles = values.map(title)
        if control.segmentCount != titles.count { control.segmentCount = titles.count }
        for (index, text) in titles.enumerated() where control.label(forSegment: index) != text {
            control.setLabel(text, forSegment: index)
        }
        if let index = values.firstIndex(of: selection), control.selectedSegment != index {
            control.selectedSegment = index
        }
        control.isEnabled = context.environment.isEnabled
    }

    /// As wide as offered; never wider than offered once the titles fit.
    func sizeThatFits(_ proposal: ProposedViewSize, nsView control: NSSegmentedControl, context: Context) -> CGSize? {
        let natural = control.intrinsicContentSize
        return CGSize(width: proposal.width ?? natural.width, height: natural.height)
    }

    func makeCoordinator() -> Coordinator { Coordinator(parent: self) }

    @MainActor
    final class Coordinator: NSObject {
        var parent: SegmentedPicker

        init(parent: SegmentedPicker) { self.parent = parent }

        @objc func changed(_ control: NSSegmentedControl) {
            guard parent.values.indices.contains(control.selectedSegment) else { return }
            parent.selection = parent.values[control.selectedSegment]
        }
    }
}
