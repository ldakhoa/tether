import SwiftUI
import TetherTheme

/// Shown when nothing is selected: a phone, the link to this Mac, and how to connect one.
struct ConnectDeviceView: View {
    var body: some View {
        VStack(spacing: 28) {
            ConnectIllustration()
            VStack(spacing: 6) {
                Text("Connect an iPhone or iPad")
                    .font(.title2.weight(.semibold))
                Text("Plug in an iPhone or iPad, unlock it and trust this Mac when it asks.\nTo use a simulator instead, add one with the + button.")
                    .foregroundStyle(.theme.secondaryText)
                    .multilineTextAlignment(.center)
            }
        }
        .padding(40)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .accessibilityElement(children: .combine)
    }
}

/// Our own drawing of a phone on a cable, a dashed link with a travelling dot, and a laptop.
struct ConnectIllustration: View {
    private let line = Color.secondary.opacity(0.75)

    var body: some View {
        ZStack {
            Ellipse()
                .fill(RadialGradient(colors: [.primary.opacity(0.07), .clear], center: .center, startRadius: 0, endRadius: 380))
                .frame(width: 760, height: 420)
            HStack(alignment: .center, spacing: 22) {
                VStack(spacing: 14) {
                    Text("iPhone or iPad")
                        .font(.callout)
                        .foregroundStyle(.theme.secondaryText)
                    phone
                    cable
                }
                link
                    .padding(.bottom, 70)
                VStack(spacing: 14) {
                    laptop
                    Text("This Mac")
                        .font(.callout)
                        .foregroundStyle(.theme.secondaryText)
                }
                .padding(.bottom, 70)
            }
        }
        .frame(height: 330)
        .accessibilityHidden(true)
    }

    private var phone: some View {
        RoundedRectangle(cornerRadius: 16, style: .continuous)
            .strokeBorder(line, lineWidth: 3)
            .frame(width: 74, height: 146)
            .overlay(alignment: .top) {
                Capsule().fill(line).frame(width: 22, height: 5).padding(.top, 9)
            }
            .overlay {
                TimelineView(.everyMinute) { context in
                    VStack(spacing: 3) {
                        Image(systemName: "lock.fill")
                            .font(.system(size: 8))
                        Text(context.date, format: .dateTime.hour(.twoDigits(amPM: .omitted)).minute())
                            .font(.system(size: 19, weight: .semibold, design: .rounded))
                            .monospacedDigit()
                    }
                    .foregroundStyle(.theme.secondaryText)
                }
            }
            .overlay(alignment: .leading) {
                VStack(spacing: 4) {
                    Capsule().fill(line).frame(width: 3, height: 12)
                    Capsule().fill(line).frame(width: 3, height: 12)
                }
                .offset(x: -5, y: -18)
            }
            .overlay(alignment: .trailing) {
                Capsule().fill(line).frame(width: 3, height: 20).offset(x: 5, y: -14)
            }
    }

    private var cable: some View {
        VStack(spacing: 0) {
            RoundedRectangle(cornerRadius: 2).fill(line).frame(width: 10, height: 8)
            RoundedRectangle(cornerRadius: 4).fill(line).frame(width: 18, height: 30)
            LinearGradient(colors: [line, .clear], startPoint: .top, endPoint: .bottom)
                .frame(width: 4, height: 54)
        }
    }

    private var link: some View {
        VStack(spacing: 14) {
            HStack(spacing: 4) {
                Image(systemName: "cable.connector")
                Text("USB or")
                Image(systemName: "wifi")
                    .padding(.leading, 6)
                Text("Wi-Fi")
            }
            .font(.callout.weight(.medium))
            .foregroundStyle(.theme.secondaryText)
            TimelineView(.animation) { context in
                let width: CGFloat = 190
                let progress = context.date.timeIntervalSinceReferenceDate.truncatingRemainder(dividingBy: 2.4) / 2.4
                ZStack(alignment: .leading) {
                    Path { path in
                        path.move(to: CGPoint(x: 0, y: 5))
                        path.addLine(to: CGPoint(x: width, y: 5))
                    }
                    .stroke(line, style: StrokeStyle(lineWidth: 2, dash: [6, 6]))
                    Circle()
                        .fill(Color.secondary)
                        .frame(width: 10, height: 10)
                        .offset(x: (width - 10) * progress)
                }
                .frame(width: width, height: 10)
            }
        }
    }

    private var laptop: some View {
        VStack(spacing: 0) {
            RoundedRectangle(cornerRadius: 6, style: .continuous)
                .strokeBorder(line, lineWidth: 3)
                .frame(width: 136, height: 88)
            UnevenRoundedRectangle(bottomLeadingRadius: 4, bottomTrailingRadius: 4)
                .fill(line)
                .frame(width: 156, height: 7)
        }
    }
}
