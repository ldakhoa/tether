import SwiftUI

/// Movement that stops when the person has asked for less of it (System Settings ▸ Accessibility ▸
/// Reduce Motion): then a change happens at once and nothing pulses.
extension Animation {
    /// This animation, or none when `reduceMotion` is on.
    func unless(_ reduceMotion: Bool) -> Animation? {
        reduceMotion ? nil : self
    }
}

extension View {
    /// Animates changes of `value`, transitions included, unless Reduce Motion is on.
    func motion(_ animation: Animation, value: some Equatable) -> some View {
        modifier(MotionModifier(animation: animation, value: value))
    }

    /// Pulses a symbol while `isActive`, unless Reduce Motion is on. The symbol is only an accent:
    /// what it stands for is also said in words.
    func pulsingSymbol(isActive: Bool = true) -> some View {
        modifier(PulsingSymbolModifier(isActive: isActive))
    }
}

private struct MotionModifier<Value: Equatable>: ViewModifier {
    let animation: Animation
    let value: Value
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    func body(content: Content) -> some View {
        content.animation(animation.unless(reduceMotion), value: value)
    }
}

private struct PulsingSymbolModifier: ViewModifier {
    let isActive: Bool
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    func body(content: Content) -> some View {
        content.symbolEffect(.pulse, isActive: isActive && !reduceMotion)
    }
}
