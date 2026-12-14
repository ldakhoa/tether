import SwiftUI

/// Your trip: the confirmation, then two rows that use the system (a reminder notification and
/// the distance to the cabin), and Done.
struct TripSheet: View {
    let model: DemoModel
    let code: String
    @Environment(\.colorScheme) private var scheme
    @Environment(\.language) private var language

    var body: some View {
        let palette = Palette(scheme)
        VStack(alignment: .leading, spacing: 0) {
            Label(language("Confirmed"), systemImage: "checkmark.seal.fill")
                .font(.subheadline.weight(.semibold))
                .foregroundStyle(palette.successInk)
                .accessibilityIdentifier("trip_status")
            Text(language("Your trip"))
                .font(.title.weight(.semibold))
                .titleTracking(-0.6)
                .foregroundStyle(palette.ink)
                .padding(.top, 6)
                .accessibilityAddTraits(.isHeader)
                .accessibilityIdentifier("trip_title")
            Text("\(language("Lakeside Cabin")) · \(language("Dolomites, Italy"))")
                .font(.subheadline)
                .foregroundStyle(palette.caption)
                .padding(.top, 4)
            VStack(spacing: 0) {
                Hairline()
                HStack(spacing: 0) {
                    Detail(title: language("Confirmation"), value: code, identifier: "trip_code")
                    Hairline(vertical: true).padding(.vertical, 2)
                    Detail(title: language("Dates"), value: language("Jun 12 – 15"), identifier: "trip_dates")
                        .padding(.leading, 16)
                }
                .fixedSize(horizontal: false, vertical: true)
                .padding(.vertical, 14)
                Hairline()
            }
            .padding(.top, 18)
            HStack {
                Text(language("Paid")).font(.body.weight(.medium))
                Spacer()
                Text("$384").font(.title3.weight(.semibold))
            }
            .foregroundStyle(palette.ink)
            .padding(.top, 16)
            .accessibilityElement(children: .combine)
            .accessibilityIdentifier("trip_total")
            VStack(spacing: 0) {
                TripActionRow(
                    systemImage: reminderSymbol, title: reminderTitle, identifier: "trip_reminder",
                    isOff: model.reminder == .off, action: model.remind)
                Hairline().padding(.leading, 56)
                TripActionRow(
                    systemImage: distanceSymbol, title: distanceTitle, identifier: "trip_distance",
                    isOff: model.distance.state == .off, isBusy: model.distance.state == .locating,
                    action: model.distance.press)
            }
            .background(palette.field, in: .rect(cornerRadius: 14, style: .continuous))
            .padding(.top, 16)
            Spacer(minLength: 16)
            PrimaryButton(title: language("Done"), identifier: "trip_done", style: .strong, action: model.finishTrip)
        }
        .onAppear(perform: model.distance.screenOpened)
        .onDisappear(perform: model.distance.screenClosed)
    }

    private var reminderTitle: String {
        switch model.reminder {
        case .idle: language("Remind me")
        case .set: language("Reminder set")
        case .off: language("Notifications are off")
        }
    }

    private var reminderSymbol: String {
        switch model.reminder {
        case .idle: "bell.fill"
        case .set: "bell.badge.fill"
        case .off: "bell.slash.fill"
        }
    }

    private var distanceTitle: String {
        switch model.distance.state {
        case .idle: language("Show distance")
        case .locating: language("Locating…")
        case .away(let kilometres): language(format: "%@ km away", kilometres.formatted(.number.grouping(.automatic)))
        case .here: language("You’re here")
        case .off: language("Location is off")
        }
    }

    private var distanceSymbol: String {
        switch model.distance.state {
        case .idle, .locating, .away: "location.fill"
        case .here: "mappin.and.ellipse"
        case .off: "location.slash.fill"
        }
    }
}

/// A row on Your trip: a tinted symbol and what the row does or found.
struct TripActionRow: View {
    let systemImage: String
    let title: String
    let identifier: String
    var isOff = false
    var isBusy = false
    let action: () -> Void
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        let palette = Palette(scheme)
        Button(action: action) {
            HStack(spacing: 12) {
                Image(systemName: systemImage)
                    .font(.system(size: 15, weight: .semibold))
                    .foregroundStyle(isOff ? palette.caption : palette.accentInk)
                    .frame(width: 32, height: 32)
                    .background(isOff ? palette.divider : palette.accentBack, in: .rect(cornerRadius: 9, style: .continuous))
                Text(title)
                    .font(.body.weight(.medium))
                    .foregroundStyle(isOff ? palette.caption : palette.ink)
                    .contentTransition(.numericText())
                Spacer(minLength: 8)
                if isBusy {
                    ProgressView()
                }
            }
            .padding(.horizontal, 12)
            .frame(minHeight: 52)
            .contentShape(.rect)
            .animation(.snappy, value: title)
        }
        .buttonStyle(PressableStyle())
        .accessibilityLabel(title)
        .accessibilityIdentifier(identifier)
    }
}
