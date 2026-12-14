import SwiftUI

struct ListingScreen: View {
    @Bindable var model: DemoModel

    var body: some View {
        let faults = model.options.auditFaults
        PhotoScreen(
            photo: $model.photo, showsActions: true, favorite: model.favorite,
            smallSaveButton: model.options.smallSaveButton || faults, unlabeledPhoto: faults,
            onBack: model.goBack, onFavorite: model.toggleFavorite
        ) {
            Group {
                switch model.sheet {
                case .details, .confirming, .reserving:
                    DetailsSheet(state: model.sheet, lowContrastLocation: faults, onReserve: model.reserve)
                case .outcome(let result):
                    OutcomeSheet(outcome: .booking(result), onViewTrip: model.viewTrip(code:), onRetry: model.reserve)
                case .notConfirmed(let failure):
                    OutcomeSheet(outcome: .notConfirmed(failure), onViewTrip: model.viewTrip(code:), onRetry: model.reserve)
                case .trip(let code):
                    TripSheet(model: model, code: code)
                }
            }
            .frame(minHeight: 300, alignment: .top)
            .transition(.opacity.combined(with: .move(edge: .bottom)))
        }
    }
}

struct DetailsSheet: View {
    /// Details, Confirming (waiting for Face ID) or Reserving.
    var state: SheetState
    /// `-LakesideAuditFaults YES`: "Dolomites, Italy" in a grey too faint against the sheet.
    var lowContrastLocation = false
    var onReserve: () -> Void
    @Environment(\.colorScheme) private var scheme
    @Environment(\.language) private var language

    var body: some View {
        let palette = Palette(scheme)
        VStack(alignment: .leading, spacing: 0) {
            Text(language("Lakeside Cabin"))
                .font(.title.weight(.semibold))
                .titleTracking(-0.6)
                .foregroundStyle(palette.ink)
                .accessibilityAddTraits(.isHeader)
                .accessibilityIdentifier("listing_title")
            HStack(spacing: 4) {
                Group {
                    Image(systemName: "mappin")
                        .imageScale(.small)
                        .accessibilityHidden(true)
                    Text(language("Dolomites, Italy"))
                        .accessibilityIdentifier("location")
                }
                .foregroundStyle(lowContrastLocation ? palette.faultGrey : palette.caption)
                Spacer()
                HStack(spacing: 3) {
                    Image(systemName: "star.fill").font(.caption)
                    Text("4.9")
                }
                .font(.subheadline.weight(.semibold))
                .foregroundStyle(palette.ink)
                .accessibilityElement(children: .ignore)
                .accessibilityLabel(language("Rated 4.9 out of 5"))
                .accessibilityIdentifier("rating")
            }
            .font(.subheadline)
            .foregroundStyle(palette.caption)
            .padding(.top, 6)
            VStack(spacing: 0) {
                Hairline()
                HStack(spacing: 0) {
                    Detail(title: language("Dates"), value: language("Jun 12 – 15"), identifier: "dates")
                    Hairline(vertical: true).padding(.vertical, 2)
                    Detail(title: language("Guests"), value: language("2 adults"), identifier: "guests")
                        .padding(.leading, 16)
                }
                .fixedSize(horizontal: false, vertical: true)
                .padding(.vertical, 14)
                Hairline()
            }
            .padding(.top, 18)
            HStack {
                Text(language("Total")).font(.body.weight(.medium))
                Spacer()
                Text("$384").font(.title3.weight(.semibold))
            }
            .foregroundStyle(palette.ink)
            .padding(.top, 16)
            .accessibilityElement(children: .combine)
            .accessibilityIdentifier("total")
            PrimaryButton(
                title: language("Reserve"), identifier: "reserve",
                busyTitle: language(state == .confirming ? "Confirming…" : "Reserving…"), isBusy: state.isBusy,
                action: onReserve)
                .padding(.top, 16)
        }
    }
}

struct Detail: View {
    let title: String
    let value: String
    let identifier: String
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        let palette = Palette(scheme)
        VStack(alignment: .leading, spacing: 4) {
            Text(title).font(.footnote).foregroundStyle(palette.caption)
            Text(value).font(.body.weight(.semibold)).foregroundStyle(palette.ink)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier(identifier)
    }
}

/// What the outcome screen reports: how a booking ended, or that the person was not confirmed.
enum Outcome: Equatable {
    case booking(BookingResult)
    case notConfirmed(BiometricConfirmation.Failure)
}

struct OutcomeSheet: View {
    let outcome: Outcome
    var onViewTrip: (String) -> Void
    var onRetry: () -> Void
    @Environment(\.colorScheme) private var scheme
    @Environment(\.language) private var language

    var body: some View {
        let palette = Palette(scheme)
        VStack(spacing: 0) {
            ZStack {
                Circle().fill(bookedCode != nil ? palette.successBack : palette.failBack)
                if bookedCode != nil {
                    Image(systemName: "checkmark").font(.system(size: 30, weight: .bold))
                } else {
                    Text("!").font(.system(size: 38, weight: .semibold))
                }
            }
            .foregroundStyle(bookedCode != nil ? palette.successInk : palette.failInk)
            .frame(width: 72, height: 72)
            .padding(.top, 4)
            .accessibilityHidden(true)
            Text(title)
                .font(.title2.weight(.semibold))
                .titleTracking(-0.5)
                .foregroundStyle(palette.ink)
                .padding(.top, 18)
                .accessibilityAddTraits(.isHeader)
                .accessibilityIdentifier("outcome_title")
            Text(message)
                .font(.subheadline)
                .foregroundStyle(palette.caption)
                .padding(.top, 6)
                .accessibilityIdentifier("outcome_message")
            if let detail {
                Text(detail)
                    .font(.footnote)
                    .foregroundStyle(palette.caption)
                    .padding(.top, 4)
                    .accessibilityIdentifier("outcome_detail")
            }
            Spacer(minLength: 24)
            if let bookedCode {
                PrimaryButton(title: language("View trip"), identifier: "outcome_action", style: .strong) { onViewTrip(bookedCode) }
            } else {
                PrimaryButton(title: language("Try again"), identifier: "outcome_action", action: onRetry)
            }
        }
        .multilineTextAlignment(.center)
        .frame(maxWidth: .infinity, minHeight: 300)
    }

    private var bookedCode: String? {
        if case .booking(.confirmed(let code)) = outcome { code } else { nil }
    }

    private var title: String {
        switch outcome {
        case .booking(.confirmed): language("You’re booked!")
        case .booking(.rejected): language("Booking failed")
        case .booking(.offline): language("No connection")
        case .notConfirmed: language("Not confirmed")
        }
    }

    private var message: String {
        switch outcome {
        case .booking(.confirmed): "\(language("Lakeside Cabin")) · \(language("Jun 12 – 15"))"
        case .booking(.rejected): language("We couldn’t confirm your stay.")
        case .booking(.offline): language("We saved your details.")
        case .notConfirmed(.unavailable): language("Biometrics are not set up on this device.")
        case .notConfirmed: language("We couldn’t confirm it’s you.")
        }
    }

    private var detail: String? {
        if case .booking(.rejected(let status?)) = outcome {
            language(format: "The server answered %lld.", status)
        } else {
            nil
        }
    }
}
