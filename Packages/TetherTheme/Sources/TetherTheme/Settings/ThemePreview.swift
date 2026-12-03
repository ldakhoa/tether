import SwiftUI

/// A miniature Tether window drawn with a theme's tokens: sidebar with a selected row, the canvas
/// with a device, and an inspector with text, a switch and a button. Purely decorative; hidden from
/// accessibility (the card that hosts it describes the theme).
public struct ThemePreview: View {
    let theme: ResolvedTheme

    public init(theme: ResolvedTheme) {
        self.theme = theme
    }

    /// The size the miniature is drawn at before it is scaled to fit, so it looks the same in a
    /// narrow and a wide grid.
    private static let designSize = CGSize(width: 240, height: 150)

    public var body: some View {
        GeometryReader { proxy in
            let scale = min(proxy.size.width / Self.designSize.width, proxy.size.height / Self.designSize.height)
            miniature
                .frame(width: Self.designSize.width, height: Self.designSize.height)
                .scaleEffect(scale, anchor: .topLeading)
                .frame(width: proxy.size.width, height: proxy.size.height, alignment: .topLeading)
        }
        .aspectRatio(Self.designSize.width / Self.designSize.height, contentMode: .fit)
        .environment(\.colorScheme, theme.colorScheme)
        .clipShape(.rect(cornerRadius: 6))
        .accessibilityHidden(true)
    }

    private var miniature: some View {
        HStack(spacing: 0) {
            sidebar
                .frame(width: Self.designSize.width * 0.27)
            Rectangle().fill(c(.separator)).frame(width: 1)
            canvas(height: Self.designSize.height)
            Rectangle().fill(c(.separator)).frame(width: 1)
            inspector
                .frame(width: Self.designSize.width * 0.28)
        }
        .background(c(.windowBackground))
    }

    private func c(_ token: ThemeToken) -> Color { theme.color(token) }

    private var sidebar: some View {
        VStack(alignment: .leading, spacing: 4) {
            Capsule().fill(c(.tertiaryText)).frame(width: 18, height: 3).padding(.bottom, 2)
            row(width: 30, selected: true)
            row(width: 24, selected: false)
            row(width: 34, selected: false)
            Spacer(minLength: 0)
        }
        .padding(5)
        .padding(.top, 8)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .background(theme.isSystem ? Color(nsColor: .windowBackgroundColor).opacity(0.6) : c(.sidebarBackground))
    }

    private func row(width: CGFloat, selected: Bool) -> some View {
        HStack(spacing: 3) {
            Circle().fill(selected ? c(.accent) : c(.secondaryText)).frame(width: 5, height: 5)
            Capsule().fill(c(.primaryText)).frame(width: width, height: 3)
        }
        .padding(.horizontal, 3)
        .frame(maxWidth: .infinity, minHeight: 10, alignment: .leading)
        .background(selected ? c(.selection) : .clear, in: .rect(cornerRadius: 3))
    }

    private func canvas(height: CGFloat) -> some View {
        ZStack {
            c(.canvasBackground)
            DeviceSilhouette(screen: c(.elevatedBackground), accent: c(.accent))
                .frame(height: height * 0.74)
        }
    }

    private var inspector: some View {
        VStack(alignment: .leading, spacing: 4) {
            Capsule().fill(c(.primaryText)).frame(width: 26, height: 3)
            Capsule().fill(c(.secondaryText)).frame(width: 20, height: 3)
            HStack(spacing: 3) {
                Capsule().fill(c(.secondaryText)).frame(width: 14, height: 3)
                Spacer(minLength: 0)
                Capsule().fill(c(.accent)).frame(width: 12, height: 7)
                    .overlay(alignment: .trailing) { Circle().fill(.white).frame(width: 5).padding(1) }
            }
            .padding(.top, 2)
            HStack(spacing: 2) {
                Circle().fill(c(.success)).frame(width: 4)
                Circle().fill(c(.warning)).frame(width: 4)
                Circle().fill(c(.error)).frame(width: 4)
            }
            Spacer(minLength: 0)
            Capsule().fill(c(.accent)).frame(height: 9)
                .overlay { Capsule().fill(c(.onAccent)).frame(width: 14, height: 2) }
        }
        .padding(5)
        .padding(.top, 8)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .background(c(.windowBackground))
    }
}

/// A generic phone outline: bezel, screen, and a sensor island. Not any particular model.
public struct DeviceSilhouette: View {
    var screen: Color
    var accent: Color

    public init(screen: Color, accent: Color) {
        self.screen = screen
        self.accent = accent
    }

    public var body: some View {
        GeometryReader { proxy in
            let height = proxy.size.height
            let width = height * 0.49
            let radius = width * 0.2
            let inset = max(1.5, width * 0.05)
            ZStack(alignment: .top) {
                RoundedRectangle(cornerRadius: radius, style: .continuous)
                    .fill(Color(white: 0.08))
                    .overlay {
                        RoundedRectangle(cornerRadius: radius, style: .continuous)
                            .strokeBorder(Color(white: 0.32), lineWidth: max(0.5, width * 0.012))
                    }
                RoundedRectangle(cornerRadius: radius - inset, style: .continuous)
                    .fill(screen)
                    .overlay(alignment: .top) {
                        VStack(spacing: height * 0.025) {
                            RoundedRectangle(cornerRadius: width * 0.04).fill(accent.opacity(0.85))
                                .frame(height: height * 0.16)
                            ForEach(0..<3, id: \.self) { _ in
                                RoundedRectangle(cornerRadius: width * 0.02).fill(accent.opacity(0.22))
                                    .frame(height: height * 0.05)
                            }
                        }
                        .padding(.horizontal, width * 0.1)
                        .padding(.top, height * 0.1)
                    }
                    .padding(inset)
                Capsule().fill(Color.black)
                    .frame(width: width * 0.3, height: max(2, width * 0.08))
                    .padding(.top, inset + height * 0.018)
            }
            .frame(width: width, height: height)
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .shadow(color: .black.opacity(0.25), radius: width * 0.06, y: width * 0.02)
        }
        .accessibilityHidden(true)
    }
}
