import SwiftUI
import UIKit

extension Color {
    static let lakesideAccent = Color(red: 0x10 / 255, green: 0x5b / 255, blue: 0xff / 255)
    static let lakesideFavorite = Color(red: 0xff / 255, green: 0x3b / 255, blue: 0x5c / 255)
    static let lakesideConfirmed = Color(red: 0x4f / 255, green: 0xd9 / 255, blue: 0x9a / 255)
}

/// The trip: the cabin's photo with its name and place, the status, the dates and the
/// confirmation number, and Save to favorites. Labels and identifiers are the phone app's.
struct TripGlance: View {
    @Binding var favorite: Bool
    let language: AppLanguage

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 10) {
                    PhotoCard(language: language)
                    Label(language("Confirmed"), systemImage: "checkmark.seal.fill")
                        .font(.footnote.weight(.semibold))
                        .foregroundStyle(Color.lakesideConfirmed)
                        .padding(.horizontal, 10)
                        .padding(.vertical, 5)
                        .background(Color.lakesideConfirmed.opacity(0.16), in: .capsule)
                        .accessibilityIdentifier("trip_status")
                    InfoTile(
                        systemImage: "calendar", title: language("Dates"), value: language("Jun 12 – 15"),
                        identifier: "dates")
                    InfoTile(
                        systemImage: "number", title: language("Confirmation"), value: "LK-2048", identifier: "trip_code",
                        isCode: true)
                    SaveButton(favorite: $favorite, language: language)
                        .padding(.top, 2)
                }
            }
            .navigationTitle("Lakeside")
            .containerBackground(Color.lakesideAccent.gradient, for: .navigation)
        }
    }
}

/// The photo with the listing's name and place over its upper part, which is forest and mountain:
/// the cabin is at the foot of the photo and stays clear of them.
struct PhotoCard: View {
    let language: AppLanguage

    var body: some View {
        // Its height follows the width: 104 points on a 40 mm watch, leaving the status on the
        // first screen, and more on the larger ones.
        Color.clear
            .aspectRatio(1.5, contentMode: .fit)
            .overlay(alignment: .bottom) {
                if let image = CabinPhoto.image {
                    Image(uiImage: image)
                        .resizable()
                        .scaledToFill()
                        .accessibilityHidden(true)
                }
            }
            .overlay {
                // Darkens the upper part, so that the name and place read over the pale rock.
                LinearGradient(
                    stops: [
                        .init(color: .black.opacity(0.75), location: 0), .init(color: .black.opacity(0.45), location: 0.4),
                        .init(color: .clear, location: 0.65),
                    ],
                    startPoint: .top, endPoint: .bottom
                )
            }
            .overlay(alignment: .topLeading) {
                VStack(alignment: .leading, spacing: 1) {
                    Text(language("Lakeside Cabin"))
                        .font(.headline)
                        .lineLimit(1)
                        .minimumScaleFactor(0.75)
                        .accessibilityAddTraits(.isHeader)
                        .accessibilityIdentifier("listing_title")
                    HStack(spacing: 3) {
                        Image(systemName: "mappin").imageScale(.small).accessibilityHidden(true)
                        Text(language("Dolomites, Italy")).accessibilityIdentifier("location")
                    }
                    .font(.caption2)
                }
                .foregroundStyle(.white)
                .padding(.horizontal, 10)
                .padding(.top, 8)
            }
            .clipShape(.rect(cornerRadius: 16, style: .continuous))
    }
}

/// A label with its symbol and the value under them, on a rounded platter. The value has the
/// platter's whole width, so that the Japanese dates stay on one line on the smallest watch.
struct InfoTile: View {
    let systemImage: String
    let title: String
    let value: String
    let identifier: String
    var isCode = false

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            Label(title, systemImage: systemImage)
                .font(.caption2)
                .foregroundStyle(.secondary)
            Text(value)
                .font(isCode ? .system(.body, design: .monospaced).weight(.semibold) : .body.weight(.semibold))
                .lineLimit(1)
                .minimumScaleFactor(0.8)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.horizontal, 12)
        .padding(.vertical, 8)
        .background(.white.opacity(0.14), in: .rect(cornerRadius: 14, style: .continuous))
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier(identifier)
    }
}

struct SaveButton: View {
    @Binding var favorite: Bool
    let language: AppLanguage

    var body: some View {
        Button {
            withAnimation(.snappy) { favorite.toggle() }
            WatchLog.info("favorite \(favorite ? "saved" : "removed")")
        } label: {
            Label(language(favorite ? "Saved" : "Save"), systemImage: favorite ? "heart.fill" : "heart")
                .font(.body.weight(.semibold))
                .foregroundStyle(favorite ? Color.lakesideFavorite : .white)
                .contentTransition(.symbolEffect(.replace))
                .frame(maxWidth: .infinity)
        }
        .buttonStyle(.bordered)
        .tint(favorite ? .lakesideFavorite : .white)
        .accessibilityLabel(language("Save to favorites"))
        .accessibilityValue(language(favorite ? "Saved" : "Not saved"))
        .accessibilityAddTraits(favorite ? .isSelected : [])
        .accessibilityIdentifier("save_favorite")
    }
}

/// The cabin photo, a JPEG copy of the phone app's WebP at the size the watch draws it: watch
/// simulators have no WebP decoder.
enum CabinPhoto {
    static let image: UIImage? = Bundle.main.url(forResource: "cabin", withExtension: "jpg")
        .flatMap { UIImage(contentsOfFile: $0.path) }
}
