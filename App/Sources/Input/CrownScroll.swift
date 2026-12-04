import CoreGraphics
import Foundation

/// How scrolling over a watch's screen, and ⌘↑ or ⌘↓, turn its Digital Crown.
///
/// watchOS reads the crown's speed, not just how far it went: a turn sent as one jump barely
/// moves a list. So every turn is spread over a short time, and the session cuts it into steps.
/// A wheel notch turns about one list row; trackpad travel turns in proportion, so content keeps
/// pace with the fingers.
enum CrownScroll {
    /// Crown units that move a watchOS list by one row. Measured on watchOS 10.2 Settings: 33
    /// units moved exactly one row whether spread over 64, 100 or 150 ms, and 99 or 165 units
    /// in one turn moved three or five rows.
    static let unitsPerRow = 33.0
    /// The height of a watchOS list row, in device points (Settings rows are 63.5).
    static let rowHeight = 63.5
    /// How long each turn takes: long enough for several steps, short enough to feel immediate.
    /// Turns that pile up meanwhile go out together (see `InputCoalescer`).
    static let turnDuration = Duration.milliseconds(64)
    /// ⌘↑ or ⌘↓: one row, a little slower so a held key reads as separate rows.
    static let keyTurnDuration = Duration.milliseconds(150)

    /// The turn for a vertical scroll of `deltaY`: lines from a wheel, or Mac points from a
    /// trackpad (`precise`), shown at `scale` Mac points per device point. Content follows the
    /// fingers, as with a drag: fingers or the wheel moving content up (negative delta) turn
    /// the crown up, toward the end of a list.
    static func turn(deltaY: CGFloat, precise: Bool, scale: CGFloat = 1) -> InputEvent? {
        guard scale > 0 else { return nil }
        let rows = precise ? -Double(deltaY / scale) / rowHeight : -Double(deltaY)
        let amount = rows * unitsPerRow
        guard amount.isFinite, amount != 0 else { return nil }
        return .crown(amount, turnDuration)
    }

    /// ⌘↑ (`up`) or ⌘↓: one row toward the end or the start of a list.
    static func keyTurn(up: Bool) -> InputEvent {
        .crown(up ? unitsPerRow : -unitsPerRow, keyTurnDuration)
    }
}
