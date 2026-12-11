import SwiftUI
import TetherRemoteClient

/// A round tile with a device glyph, drawn as the Mac app's sidebar draws it: a running phone or
/// tablet has a lit screen inside a dark bezel, a stopped one is a dim outline. A status dot on
/// the tile's bottom-leading edge says what the glyph cannot: starting or stopping, or unavailable.
/// The tile grows with the text size.
struct DeviceTile: View {
    /// The tile's width and height at the default text size, as on the Mac.
    static let baseSize: CGFloat = 36

    let platform: RemoteDevicePlatform
    var isActive = false
    var dotColor: Color?
    @ScaledMetric(relativeTo: .body) private var scaledSize = DeviceTile.baseSize

    /// Grows with the text, but not past the point where it would crowd the row.
    private var size: CGFloat { min(scaledSize, 56) }

    var body: some View {
        Circle()
            .fill(Color(uiColor: .tertiarySystemFill))
            .frame(width: size, height: size)
            .overlay {
                DeviceGlyph(platform: platform, isActive: isActive)
                    // Drawn at the Mac's sizes and scaled with the tile, so its proportions hold.
                    .scaleEffect(size / Self.baseSize)
            }
            // The dot's centre sits on the tile's edge.
            .overlay(alignment: .bottomLeading) {
                if let dotColor {
                    Circle()
                        .fill(dotColor)
                        .overlay(Circle().strokeBorder(Color(uiColor: .systemBackground), lineWidth: 1.5))
                        .frame(width: size * 10 / Self.baseSize, height: size * 10 / Self.baseSize)
                }
            }
            .accessibilityHidden(true)
    }
}

/// The glyph on a `DeviceTile`. Phones and tablets are drawn here: their symbols have no
/// lit-screen variant. Watches, TVs and headsets use their symbol, filled when running. Android
/// devices are drawn as phones, since the list does not know which are tablets.
private struct DeviceGlyph: View {
    let platform: RemoteDevicePlatform
    let isActive: Bool

    private enum Drawn {
        /// An all-screen phone: a pill at the top for the sensors, the Home indicator below.
        case phone
        case tablet

        init?(_ platform: RemoteDevicePlatform) {
            switch platform {
            case .ios, .android: self = .phone
            case .ipadOs: self = .tablet
            case .watchOs, .tvOs, .visionOs: return nil
            }
        }

        var size: CGSize {
            switch self {
            case .phone: CGSize(width: 12, height: 22)
            case .tablet: CGSize(width: 16, height: 22)
            }
        }

        var cornerRadius: CGFloat {
            switch self {
            case .phone: 3.25
            case .tablet: 2.75
            }
        }
    }

    /// The outline of a stopped device and the marks on its dark screen.
    private var dimLine: Color { Color(uiColor: .tertiaryLabel) }

    var body: some View {
        if let drawn = Drawn(platform) {
            let outline = RoundedRectangle(cornerRadius: drawn.cornerRadius, style: .continuous)
            // The bezel and the marks on the screen: near black around a lit screen, dim otherwise.
            let line = isActive ? Color.black.opacity(0.85) : dimLine
            outline
                // A lit screen takes the accent; a dark one is a shade lighter than the tile.
                .fill(isActive ? Color.accentColor : dimLine.opacity(0.16))
                // The screen's light: brighter towards the bottom.
                .overlay {
                    if isActive {
                        outline.fill(LinearGradient(colors: [.white.opacity(0), .white.opacity(0.35)], startPoint: .top, endPoint: .bottom))
                    }
                }
                .overlay { outline.strokeBorder(line, lineWidth: isActive ? 1.25 : 1) }
                .overlay(alignment: .top) {
                    if drawn == .phone {
                        Capsule().fill(line).frame(width: 3.5, height: 1.25).padding(.top, 2.25)
                    }
                }
                .overlay(alignment: .bottom) {
                    Capsule().fill(line)
                        .frame(width: drawn == .tablet ? 6 : 5, height: isActive ? 1.25 : 1)
                        .padding(.bottom, 2.25)
                }
                .frame(width: drawn.size.width, height: drawn.size.height)
                // A device does not mirror itself in a right-to-left list.
                .environment(\.layoutDirection, .leftToRight)
        } else {
            Image(systemName: platform.symbolName)
                .symbolVariant(isActive ? .fill : .none)
                .font(.system(size: 17))
                .foregroundStyle(isActive ? Color.accentColor : dimLine)
        }
    }
}
