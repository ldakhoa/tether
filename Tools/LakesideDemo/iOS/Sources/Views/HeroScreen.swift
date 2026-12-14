import SwiftUI

/// Whether a screen of this size shows the picture and the sheet side by side: the inner display
/// of an open iPhone Duo, an iPad, or a phone turned on its side. Phones held upright and the
/// Duo's cover display keep one column.
enum WideLayout {
    static func isWide(_ size: CGSize) -> Bool {
        size.width > size.height || size.width >= 700
    }
}

/// The layout every screen but Stays shares: a picture edge to edge (the photos, or the camera on
/// Check in) and a sheet. In one column the sheet sits over the picture's lower edge; on a wide
/// screen the picture fills the left half and the sheet is centred in the right half. Back and
/// Save to favorites float over the picture.
struct HeroScreen<Hero: View, Sheet: View>: View {
    var showsBack: Bool
    var showsFavorite = false
    var favorite = false
    var smallSaveButton = false
    var onBack: () -> Void = {}
    var onFavorite: () -> Void = {}
    /// The picture, given the space at its bottom that the sheet covers.
    @ViewBuilder var hero: (_ bottomInset: CGFloat) -> Hero
    @ViewBuilder var sheet: Sheet

    @Environment(\.colorScheme) private var scheme
    @Environment(\.language) private var language
    private let overlap: CGFloat = 28

    var body: some View {
        GeometryReader { proxy in
            let insets = proxy.safeAreaInsets
            let full = CGSize(
                width: proxy.size.width + insets.leading + insets.trailing,
                height: proxy.size.height + insets.top + insets.bottom)
            if WideLayout.isWide(full) {
                wide(full: full, insets: insets)
            } else {
                column
            }
        }
        .background(Palette(scheme).sheet)
    }

    /// The picture on top and the sheet over its lower edge, as on a phone.
    private var column: some View {
        ZStack(alignment: .top) {
            VStack(spacing: -overlap) {
                // Edge to edge, also under the side strip the Duo's cover display keeps for its
                // status bar, so the picture is as wide as the screen.
                hero(overlap)
                    .ignoresSafeArea(edges: [.top, .horizontal])
                // At its own height, so the picture keeps its size from Details to the outcome.
                sheet
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.horizontal, 20)
                    .padding(.top, 24)
                    .padding(.bottom, 12)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background {
                        UnevenRoundedRectangle(topLeadingRadius: overlap, topTrailingRadius: overlap, style: .continuous)
                            .fill(Palette(scheme).sheet)
                            .ignoresSafeArea(edges: [.bottom, .horizontal])
                    }
            }
            if showsBack {
                actions
            }
        }
    }

    /// The picture in the left half, edge to edge, and the sheet centred in the right half.
    private func wide(full: CGSize, insets: EdgeInsets) -> some View {
        let half = full.width / 2
        return ZStack(alignment: .topLeading) {
            // Laid out in the full screen, so the picture reaches the screen's middle whatever the
            // leading inset (an iPhone in landscape has one; the Duo's inner display does not).
            hero(insets.bottom)
                .frame(width: half)
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .leading)
                .ignoresSafeArea()
            HStack(spacing: 0) {
                Color.clear
                    .frame(width: max(0, half - insets.leading))
                    .overlay(alignment: .top) {
                        if showsBack {
                            actions
                                // The inner display has no status bar inset at the top.
                                .padding(.top, insets.top > 0 ? 0 : 8)
                        }
                    }
                ScrollView {
                    sheet
                        .fixedSize(horizontal: false, vertical: true)
                        .frame(maxWidth: 420, alignment: .leading)
                        .padding(.horizontal, 32)
                        .padding(.vertical, 24)
                        .frame(maxWidth: .infinity, minHeight: full.height - insets.top - insets.bottom)
                }
                .scrollBounceBehavior(.basedOnSize)
                .scrollIndicators(.hidden)
            }
        }
    }

    private var actions: some View {
        HStack {
            ChipButton(systemImage: "chevron.left", label: language("Back"), identifier: "back", action: onBack)
            Spacer()
            if showsFavorite {
                ChipButton(
                    systemImage: favorite ? "heart.fill" : "heart", label: language("Save to favorites"),
                    identifier: "save_favorite", isSelected: favorite, isSmall: smallSaveButton,
                    tint: favorite ? .favorite : nil, action: onFavorite
                )
                .accessibilityValue(language(favorite ? "Saved" : "Not saved"))
            }
        }
        .padding(.horizontal, 12)
        .padding(.top, 4)
    }
}

/// A HeroScreen whose picture is the swipeable pair of photos.
struct PhotoScreen<Sheet: View>: View {
    @Binding var photo: Int
    var showsActions: Bool
    var showsFavorite = true
    var favorite = false
    var smallSaveButton = false
    /// `-LakesideAuditFaults YES`: the photo has no accessibility label.
    var unlabeledPhoto = false
    var onBack: () -> Void = {}
    var onFavorite: () -> Void = {}
    @ViewBuilder var sheet: Sheet

    var body: some View {
        HeroScreen(
            showsBack: showsActions, showsFavorite: showsActions && showsFavorite, favorite: favorite,
            smallSaveButton: smallSaveButton, onBack: onBack, onFavorite: onFavorite
        ) { bottomInset in
            PhotoPager(selection: $photo, bottomInset: bottomInset, isUnlabeled: unlabeledPhoto)
        } sheet: {
            sheet
        }
    }
}

struct PhotoPager: View {
    @Binding var selection: Int
    var bottomInset: CGFloat
    var isUnlabeled = false
    @Environment(\.language) private var language

    var body: some View {
        GeometryReader { proxy in
            ScrollView(.horizontal) {
                LazyHStack(spacing: 0) {
                    ForEach(Photo.allCases) { photo in
                        PhotoImage(photo: photo)
                            .frame(width: proxy.size.width, height: proxy.size.height)
                            .clipped()
                            .id(photo.rawValue)
                    }
                }
                .scrollTargetLayout()
            }
            .scrollTargetBehavior(.paging)
            .scrollIndicators(.hidden)
            .scrollPosition(id: Binding(get: { selection }, set: { selection = $0 ?? selection }))
            // Where the pager starts. The position above alone leaves the two-column layout on the
            // first picture while the dots show the chosen one.
            .defaultScrollAnchor(
                UnitPoint(x: CGFloat(selection) / CGFloat(max(Photo.allCases.count - 1, 1)), y: 0.5))
            .overlay {
                LinearGradient(
                    stops: [
                        .init(color: Color(hex: 0x0b182c, opacity: 0.42), location: 0),
                        .init(color: .clear, location: 0.38),
                        .init(color: .clear, location: 0.73),
                        .init(color: Color(hex: 0x021126, opacity: 0.3), location: 1),
                    ], startPoint: .top, endPoint: .bottom
                )
                .allowsHitTesting(false)
            }
            .overlay(alignment: .bottom) {
                HStack(spacing: 6) {
                    ForEach(Photo.allCases) { photo in
                        Circle()
                            .fill(.white.opacity(photo.rawValue == selection ? 1 : 0.5))
                            .frame(width: 6, height: 6)
                    }
                }
                .padding(.bottom, bottomInset + 16)
                .accessibilityHidden(true)
            }
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(isUnlabeled ? "" : language(format: "Photo %lld of %lld", selection + 1, Photo.allCases.count))
        .accessibilityValue(isUnlabeled ? "" : (Photo(rawValue: selection)?.caption).map { language($0) } ?? "")
        .accessibilityAddTraits(.isImage)
        .accessibilityAdjustableAction { direction in
            switch direction {
            case .increment: selection = min(selection + 1, Photo.allCases.count - 1)
            case .decrement: selection = max(selection - 1, 0)
            @unknown default: break
            }
        }
        .accessibilityIdentifier("photo_pager")
    }
}

struct PhotoImage: View {
    let photo: Photo

    /// Where the crop is centred when the photo is cut at the top and bottom: both subjects, the
    /// cabin and the boat, sit low in their pictures.
    private let focus = CGPoint(x: 0.5, y: 0.7)

    var body: some View {
        if let image = Photo.images[photo] {
            GeometryReader { proxy in
                let scale = max(proxy.size.width / image.size.width, proxy.size.height / image.size.height)
                let drawn = CGSize(width: image.size.width * scale, height: image.size.height * scale)
                Image(uiImage: image)
                    .resizable()
                    .frame(width: drawn.width, height: drawn.height)
                    .offset(
                        x: (proxy.size.width - drawn.width) * focus.x,
                        y: (proxy.size.height - drawn.height) * focus.y)
            }
            .clipped()
        } else {
            LinearGradient(colors: [Color(hex: 0x5b7d99), Color(hex: 0x2c4a3e)], startPoint: .top, endPoint: .bottom)
        }
    }
}

struct RootView: View {
    let model: DemoModel

    var body: some View {
        ZStack {
            switch model.screen {
            case .signIn:
                SignInScreen(model: model)
                    .transition(.opacity)
            case .stays:
                StaysScreen(model: model)
                    .transition(.move(edge: .leading))
            case .listing:
                ListingScreen(model: model)
                    .transition(.move(edge: .trailing))
            case .rules:
                HouseRulesScreen(model: model)
                    .transition(.move(edge: .trailing))
            case .checkIn:
                CheckInScreen(model: model)
                    .transition(.move(edge: .trailing))
            }
        }
        .tint(.accent)
        .environment(\.language, model.language)
        .modifier(LanguageLocale(choice: model.options.language))
    }
}

/// With `-LakesideLanguage en|ja`, the chosen language's locale, so Japanese is set in Japanese
/// fonts on an English device. With `system` the device's own locale stays.
struct LanguageLocale: ViewModifier {
    let choice: LanguageChoice

    func body(content: Content) -> some View {
        if choice == .system {
            content
        } else {
            content.environment(\.locale, choice.resolved.locale)
        }
    }
}
