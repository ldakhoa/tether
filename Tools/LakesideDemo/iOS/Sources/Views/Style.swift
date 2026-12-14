import SwiftUI

extension Color {
    init(hex: UInt32, opacity: Double = 1) {
        self.init(
            .sRGB, red: Double((hex >> 16) & 0xff) / 255, green: Double((hex >> 8) & 0xff) / 255,
            blue: Double(hex & 0xff) / 255, opacity: opacity)
    }

    static let accent = Color(hex: 0x105bff)
    static let favorite = Color(hex: 0xff3b5c)
}

extension EnvironmentValues {
    /// The language of the app's own texts; views call it to translate: `language("Reserve")`.
    @Entry var language = AppLanguage.en
}

/// The tightened letter spacing of the English headings. Japanese keeps the font's own spacing,
/// as its characters are already set close.
struct TitleTracking: ViewModifier {
    let amount: CGFloat
    @Environment(\.language) private var language

    func body(content: Content) -> some View {
        content.tracking(language == .ja ? 0 : amount)
    }
}

extension View {
    func titleTracking(_ amount: CGFloat) -> some View {
        modifier(TitleTracking(amount: amount))
    }
}

/// The app's colours, in light and dark.
struct Palette {
    let isDark: Bool

    init(_ scheme: ColorScheme) {
        isDark = scheme == .dark
    }

    var sheet: Color { isDark ? Color(hex: 0x16171c) : .white }
    var ink: Color { isDark ? .white : Color(hex: 0x15161b) }
    var caption: Color { isDark ? Color(hex: 0xb9becd) : Color(hex: 0x717580) }
    var divider: Color { isDark ? Color(hex: 0x373943) : Color(hex: 0xe9e9ee) }
    var field: Color { isDark ? Color(hex: 0x22242b) : Color(hex: 0xf6f7f8) }
    var fieldBorder: Color { isDark ? Color(hex: 0x3a3d47) : Color(hex: 0xdcdee4) }
    var chip: Color { isDark ? Color(hex: 0x14141a, opacity: 0.9) : Color.white.opacity(0.92) }
    var chipInk: Color { isDark ? .white : Color(hex: 0x15171d) }
    var strong: Color { isDark ? .white : Color(hex: 0x18191d) }
    var strongInk: Color { isDark ? Color(hex: 0x15161b) : .white }
    var successBack: Color { isDark ? Color(hex: 0x0f3a27) : Color(hex: 0xdbf8e9) }
    var successInk: Color { isDark ? Color(hex: 0x4fd99a) : Color(hex: 0x029256) }
    var failBack: Color { isDark ? Color(hex: 0x45201a) : Color(hex: 0xffe7e2) }
    var failInk: Color { isDark ? Color(hex: 0xff7a63) : Color(hex: 0xd43a22) }
    /// The tinted square behind a row's symbol.
    var accentBack: Color { isDark ? Color(hex: 0x182a52) : Color(hex: 0xe6eeff) }
    var accentInk: Color { isDark ? Color(hex: 0x7aa5ff) : Color.accent }
    /// `-LakesideAuditFaults YES`: a grey with too little contrast against the sheet.
    var faultGrey: Color { isDark ? Color(hex: 0x4a4d55) : Color(hex: 0xb8bcc4) }
}

struct PressableStyle: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .scaleEffect(configuration.isPressed ? 0.97 : 1)
            .opacity(configuration.isPressed ? 0.85 : 1)
            .animation(.snappy(duration: 0.18), value: configuration.isPressed)
    }
}

struct PrimaryButton: View {
    enum Style { case accent, strong }

    let title: String
    let identifier: String
    var busyTitle: String?
    var isBusy = false
    var style = Style.accent
    let action: () -> Void

    @Environment(\.colorScheme) private var scheme

    var body: some View {
        let palette = Palette(scheme)
        Button(action: action) {
            HStack(spacing: 10) {
                if isBusy {
                    ProgressView().tint(style == .accent ? .white : palette.strongInk)
                }
                Text(isBusy ? busyTitle ?? title : title)
            }
            .font(.headline)
            .foregroundStyle(style == .accent ? .white : palette.strongInk)
            .frame(maxWidth: .infinity, minHeight: 52)
            .background(style == .accent ? Color.accent : palette.strong, in: .rect(cornerRadius: 14, style: .continuous))
            .contentShape(.rect)
        }
        .buttonStyle(PressableStyle())
        .disabled(isBusy)
        .accessibilityIdentifier(identifier)
    }
}

struct Hairline: View {
    @Environment(\.colorScheme) private var scheme
    var vertical = false

    var body: some View {
        Rectangle()
            .fill(Palette(scheme).divider)
            .frame(width: vertical ? 1 : nil, height: vertical ? nil : 1)
    }
}

/// A round button over the photo: Back and Save to favorites.
struct ChipButton: View {
    let systemImage: String
    let label: String
    let identifier: String
    var isSelected = false
    var isSmall = false
    var tint: Color?
    let action: () -> Void

    @Environment(\.colorScheme) private var scheme

    var body: some View {
        let palette = Palette(scheme)
        let size: CGFloat = isSmall ? 22 : 36
        Button(action: action) {
            Image(systemName: systemImage)
                .font(.system(size: isSmall ? 11 : 16, weight: .semibold))
                .foregroundStyle(tint ?? palette.chipInk)
                .frame(width: size, height: size)
                .background(palette.chip, in: .circle)
                .frame(width: isSmall ? size : 44, height: isSmall ? size : 44)
                .contentShape(.rect)
        }
        .buttonStyle(PressableStyle())
        .accessibilityLabel(label)
        .accessibilityAddTraits(isSelected ? .isSelected : [])
        .accessibilityIdentifier(identifier)
    }
}

struct FieldStyle: ViewModifier {
    @Environment(\.colorScheme) private var scheme

    func body(content: Content) -> some View {
        let palette = Palette(scheme)
        content
            .foregroundStyle(palette.ink)
            .padding(.horizontal, 16)
            .frame(minHeight: 50)
            .background(palette.field, in: .rect(cornerRadius: 12, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(palette.fieldBorder))
    }
}

/// A sheet's heading, as on Sign in, the listing and Your trip.
struct SheetTitle: View {
    let text: String
    let identifier: String
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        Text(text)
            .font(.title.weight(.semibold))
            .titleTracking(-0.6)
            .foregroundStyle(Palette(scheme).ink)
            .accessibilityAddTraits(.isHeader)
            .accessibilityIdentifier(identifier)
    }
}
