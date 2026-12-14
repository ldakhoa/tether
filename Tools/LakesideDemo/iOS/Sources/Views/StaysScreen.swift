import SwiftUI

/// Where Back goes: the one stay, then Check in and House rules.
struct StaysScreen: View {
    let model: DemoModel
    @Environment(\.language) private var language

    var body: some View {
        NavigationStack {
            List {
                Section {
                    VStack(alignment: .leading, spacing: 0) {
                        Button(action: model.openListing) {
                            StayRow(favorite: model.favorite)
                        }
                        .buttonStyle(.plain)
                        .accessibilityIdentifier("stay_lakeside_cabin")
                        if let trip = model.trips.last {
                            BookedLine(code: trip.id)
                        }
                    }
                } footer: {
                    Text(language("One stay matches Jun 12 – 15 for 2 adults."))
                }
                Section {
                    Button(action: model.openCheckIn) {
                        LinkRow(title: language("Check in"), systemImage: "qrcode.viewfinder")
                    }
                    .accessibilityIdentifier("check_in")
                    Button(action: model.openRules) {
                        LinkRow(title: language("House rules"), systemImage: "list.bullet.rectangle.portrait")
                    }
                    .accessibilityIdentifier("house_rules")
                }
            }
            .navigationTitle(language("Stays"))
            .toolbar {
                ToolbarItem(placement: .topBarTrailing) {
                    Button(language("Sign out"), action: model.signOut)
                        .accessibilityIdentifier("sign_out")
                }
            }
        }
    }
}

struct StayRow: View {
    let favorite: Bool
    @Environment(\.language) private var language

    var body: some View {
        HStack(spacing: 14) {
            PhotoImage(photo: .cabin)
                .frame(width: 64, height: 64)
                .clipShape(.rect(cornerRadius: 12, style: .continuous))
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 3) {
                Text(language("Lakeside Cabin")).font(.headline)
                Text("\(language("Dolomites, Italy")) · ★ 4.9").font(.subheadline).foregroundStyle(.secondary)
                Text(language("$128 night · $384 total")).font(.subheadline)
            }
            Spacer(minLength: 8)
            if favorite {
                Image(systemName: "heart.fill")
                    .foregroundStyle(Color.favorite)
                    .accessibilityLabel(language("Saved"))
            }
            Image(systemName: "chevron.right")
                .font(.footnote.weight(.semibold))
                .foregroundStyle(.tertiary)
                .accessibilityHidden(true)
        }
        .padding(.vertical, 4)
        .contentShape(.rect)
        .accessibilityElement(children: .combine)
    }
}

/// The cabin row's second line once `trips.json` holds a booking.
struct BookedLine: View {
    let code: String
    @Environment(\.colorScheme) private var scheme
    @Environment(\.language) private var language

    var body: some View {
        HStack(spacing: 5) {
            Image(systemName: "checkmark.circle.fill")
            Text(language(format: "Booked, %@", code))
        }
        .font(.subheadline.weight(.semibold))
        .foregroundStyle(Palette(scheme).successInk)
        // Lined up with the row's text, right of the photo.
        .padding(.leading, 78)
        .padding(.bottom, 4)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(language(format: "Booked, %@", code))
        .accessibilityIdentifier("stay_status")
    }
}

/// A row that opens another screen, as in Settings.
struct LinkRow: View {
    let title: String
    let systemImage: String

    var body: some View {
        HStack {
            Label {
                Text(title).foregroundStyle(.primary)
            } icon: {
                Image(systemName: systemImage).foregroundStyle(Color.accent)
            }
            Spacer()
            Image(systemName: "chevron.right")
                .font(.footnote.weight(.semibold))
                .foregroundStyle(.tertiary)
                .accessibilityHidden(true)
        }
        .contentShape(.rect)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(title)
        .accessibilityAddTraits(.isButton)
    }
}
