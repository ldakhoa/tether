import SwiftUI
import TetherTheme

/// Shown when nothing is selected: the icon's puppeteer waiting for a device, and how to connect one.
struct ConnectDeviceView: View {
    var body: some View {
        VStack(spacing: 20) {
            ConnectIllustration()
            VStack(spacing: 6) {
                Text("Connect a Device")
                    .font(.title2.weight(.semibold))
                Text("Plug in an iPhone, iPad or Android device, unlock it and trust this Mac when it asks.\nTo use a simulator or emulator instead, add one with the + button.")
                    .foregroundStyle(.theme.secondaryText)
                    .multilineTextAlignment(.center)
            }
        }
        .padding(40)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .accessibilityElement(children: .combine)
    }
}

/// The app icon's puppeteer with nothing on its strings: the agent bot hovers with the marionette
/// bar over the outline of the phone that is not there yet, its loose strings swinging and the
/// sparkles around it twinkling. The bot and the outline are images drawn by
/// `Tools/make-icon.swift --empty-state`; the strings and sparkles are drawn here, at the places
/// that script leaves for them.
struct ConnectIllustration: View {
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.colorScheme) private var colorScheme

    /// The size of both images, in points.
    private static let size = CGSize(width: 240, height: 302)
    /// Where the strings leave the bar.
    private static let barY: CGFloat = 106.3

    private struct Strand {
        let x: CGFloat, length: CGFloat
        /// Largest swing in degrees, seconds per swing, and where in the swing it starts.
        let swing: Double, period: Double, phase: Double
    }

    private struct Sparkle {
        let center: CGPoint, radius: CGFloat, color: Color
        let period: Double, phase: Double
    }

    private static let strands = [
        Strand(x: 58.3, length: 80.9, swing: 5, period: 2.9, phase: 0),
        Strand(x: 120, length: 35, swing: 7, period: 1.9, phase: 1.3),
        Strand(x: 181.7, length: 67.9, swing: 4.5, period: 2.6, phase: 2.4),
    ]

    private static let gold = Color(red: 0.965, green: 0.749, blue: 0.345)
    private static let mint = Color(red: 0.541, green: 0.839, blue: 0.682)
    private static let coral = Color(red: 0.949, green: 0.545, blue: 0.463)
    private static let ink = Color(red: 0.353, green: 0.243, blue: 0.2)

    private static let sparkles = [
        Sparkle(center: CGPoint(x: 21.9, y: 83), radius: 7.5, color: gold, period: 2.8, phase: 0),
        Sparkle(center: CGPoint(x: 221.5, y: 90.5), radius: 6.5, color: mint, period: 3.4, phase: 1.1),
        Sparkle(center: CGPoint(x: 26.7, y: 259.2), radius: 4.8, color: mint, period: 2.3, phase: 2.6),
        Sparkle(center: CGPoint(x: 218.1, y: 269.5), radius: 5.5, color: gold, period: 3.1, phase: 4),
    ]

    var body: some View {
        TimelineView(.animation(paused: reduceMotion)) { context in
            let time = reduceMotion ? 0 : context.date.timeIntervalSinceReferenceDate
            ZStack {
                Image("EmptyStateSlot")
                ForEach(Self.sparkles.indices, id: \.self) { index in
                    sparkle(Self.sparkles[index], at: time)
                }
                ZStack {
                    ForEach(Self.strands.indices, id: \.self) { index in
                        strand(Self.strands[index], at: time)
                    }
                    Image("EmptyStateRig")
                }
                .offset(y: sin(time / 3.6 * 2 * .pi) * 4)
            }
            .frame(width: Self.size.width, height: Self.size.height)
        }
        .accessibilityHidden(true)
    }

    /// One loose string swinging from the bar like a pendulum, with its knot at the end.
    private func strand(_ strand: Strand, at time: Double) -> some View {
        let angle = strand.swing * .pi / 180 * sin(time / strand.period * 2 * .pi + strand.phase)
        let top = CGPoint(x: strand.x, y: Self.barY)
        let end = CGPoint(x: top.x + strand.length * sin(angle), y: top.y + strand.length * cos(angle))
        let thread = colorScheme == .dark
            ? Color(red: 0.79, green: 0.69, blue: 0.64)
            : Color(red: 0.604, green: 0.478, blue: 0.424)
        return ZStack {
            Path { path in
                path.move(to: top)
                path.addLine(to: end)
            }
            .stroke(thread, style: StrokeStyle(lineWidth: 1.5, lineCap: .round))
            Circle()
                .fill(Self.coral)
                .overlay(Circle().strokeBorder(Self.ink, lineWidth: 1.5))
                .frame(width: 9, height: 9)
                .position(end)
        }
    }

    private func sparkle(_ sparkle: Sparkle, at time: Double) -> some View {
        // 0 at its dimmest, 1 at its brightest.
        let glow = (sin(time / sparkle.period * 2 * .pi + sparkle.phase) + 1) / 2
        return SparkleShape()
            .fill(sparkle.color)
            .frame(width: sparkle.radius * 2, height: sparkle.radius * 2)
            .scaleEffect(0.7 + 0.3 * glow)
            .opacity(0.45 + 0.55 * glow)
            .position(sparkle.center)
    }
}

/// A four-pointed star with pinched sides, as on the app icon.
private struct SparkleShape: Shape {
    func path(in rect: CGRect) -> Path {
        let c = CGPoint(x: rect.midX, y: rect.midY)
        let r = min(rect.width, rect.height) / 2
        let k = r * 0.18
        var path = Path()
        path.move(to: CGPoint(x: c.x, y: c.y - r))
        path.addQuadCurve(to: CGPoint(x: c.x + r, y: c.y), control: CGPoint(x: c.x + k, y: c.y - k))
        path.addQuadCurve(to: CGPoint(x: c.x, y: c.y + r), control: CGPoint(x: c.x + k, y: c.y + k))
        path.addQuadCurve(to: CGPoint(x: c.x - r, y: c.y), control: CGPoint(x: c.x - k, y: c.y + k))
        path.addQuadCurve(to: CGPoint(x: c.x, y: c.y - r), control: CGPoint(x: c.x - k, y: c.y - k))
        path.closeSubpath()
        return path
    }
}
