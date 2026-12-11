import SwiftUI

/// A segmented control while its segments fit the width offered, otherwise the inspector's
/// pop-up button at the leading edge, in a heavier text style so it reads as the title of the
/// list below it, as Apple's inspectors switch in a narrow column.
///
/// A segmented `Picker` makes every segment as wide as the widest title and draws at that width
/// even when offered less, so four titles such as "Crashes", "Spins", "Logs" and "Diagnostics"
/// would run past the inspector's column and cut the tab on both sides.
struct AdaptivePicker<Value: Hashable>: View {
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

    var body: some View {
        ViewThatFits(in: .horizontal) {
            Picker(label, selection: $selection) {
                ForEach(values, id: \.self) { Text(title($0)).tag($0) }
            }
            .pickerStyle(.segmented)
            .labelsHidden()
            .fixedSize()
            PopUpMenu(label, selection: $selection, valueTitle: title(selection), font: .headline) {
                ForEach(values, id: \.self) { Text(title($0)).tag($0) }
            }
            .fixedSize()
            .frame(maxWidth: .infinity, alignment: .leading)
        }
    }
}
