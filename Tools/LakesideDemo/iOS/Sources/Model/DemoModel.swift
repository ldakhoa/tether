import SwiftUI

enum Screen: Sendable {
    case signIn, stays, listing, rules, checkIn
}

/// What the listing's sheet shows.
enum SheetState: Equatable, Sendable {
    case details
    /// Waiting for Face ID, with `-LakesideConfirm biometrics`.
    case confirming
    case reserving
    case outcome(BookingResult)
    /// The person was not confirmed, so nothing was booked.
    case notConfirmed(BiometricConfirmation.Failure)
    case trip(code: String)

    /// Reserve is busy: it neither books again nor takes another press.
    var isBusy: Bool { self == .confirming || self == .reserving }
}

/// The whole app's state. Everything starts from the launch options; only `-LakesideRemember YES`
/// makes the app read or write anything that outlives it.
@MainActor
@Observable
final class DemoModel {
    static let testEmail = "sam@example.com"
    static let testPassword = "lakeside42"

    private let launchOptions: DemoOptions
    private(set) var options: DemoOptions
    private(set) var screen = Screen.signIn {
        didSet {
            // Each visit to House rules starts unagreed; leaving and coming back starts again.
            if screen == .rules, oldValue != .rules {
                rulesAgreed = false
                rulesLoadLogged = false
            }
        }
    }
    /// Whether the House rules page was agreed to in this visit. The web view is made again when
    /// the layout changes (a rotation), and presses "I agree" on the new page when this is set.
    var rulesAgreed = false
    /// Whether this visit has logged `rules loaded`, so a page made again does not log it twice.
    var rulesLoadLogged = false
    private(set) var favorite = false
    private(set) var sheet = SheetState.details
    var photo = Photo.cabin.rawValue
    var email = ""
    var password = ""
    private(set) var signInError: String?
    private(set) var isSigningIn = false
    private(set) var reminder = ReminderState.idle
    let distance = DistanceTracker()
    /// The bookings in `trips.json`, read only with `-LakesideRemember YES`.
    private(set) var trips: [SavedTrip] = []
    private var attempts = 0
    private var generation = 0

    init(options: DemoOptions) {
        launchOptions = options
        self.options = options
        let restored = reset(to: options, logsRestore: false)
        AppLog.info(
            "launch screen=\(options.screen.rawValue) signedIn=\(AppLog.yesNo(screen != .signIn))"
                + " scenario=\(options.scenario.rawValue) server=\(options.server?.absoluteString ?? "none")"
                + " remember=\(AppLog.yesNo(options.remember)) language=\(language.rawValue)")
        // After the launch line, so the launch is always the first line of a run.
        if restored { AppLog.info("session restored") }
    }

    /// The language the app's own texts are shown in.
    var language: AppLanguage { options.language.resolved }

    /// Starts over with these options. Returns whether a remembered session signed the app in,
    /// which is logged here unless `logsRestore` is false.
    @discardableResult
    func reset(to options: DemoOptions, logsRestore: Bool = true) -> Bool {
        if options.language != self.options.language {
            options.language.preferForThisRun()
        }
        self.options = options
        generation += 1
        var signedIn = options.signedIn || options.screen != .start
        var restored = false
        if options.remember {
            trips = TripStore.read()
            if SessionStore.read() != nil {
                signedIn = true
                restored = true
                if logsRestore { AppLog.info("session restored") }
            }
        } else {
            trips = []
        }
        favorite = options.favorite
        sheet = .details
        photo = options.photo.rawValue
        email = ""
        password = ""
        signInError = nil
        isSigningIn = false
        attempts = 0
        reminder = .idle
        switch (signedIn, options.screen) {
        case (false, _): screen = .signIn
        case (true, .start): screen = .listing
        case (true, .stays): screen = .stays
        case (true, .trip):
            screen = .listing
            sheet = .trip(code: BookingClient.defaultCode)
        case (true, .rules): screen = .rules
        case (true, .checkin): screen = .checkIn
        }
        return restored
    }

    // MARK: Links

    func open(_ url: URL) {
        guard url.scheme?.lowercased() == "lakeside-demo", let host = url.host()?.lowercased() else { return }
        switch host {
        case "reset":
            AppLog.info("deep_link reset")
            reset(to: launchOptions)
        case "configure":
            AppLog.info("deep_link configure")
            var options = options
            let items = URLComponents(url: url, resolvingAgainstBaseURL: false)?.queryItems ?? []
            options.apply(Dictionary(items.map { ($0.name, $0.value ?? "") }, uniquingKeysWith: { _, last in last }))
            reset(to: options)
        case "stays":
            AppLog.info("deep_link stays")
            go(to: .stays)
        case "trip":
            AppLog.info("deep_link trip")
            showTrip()
        case "rules":
            AppLog.info("deep_link rules")
            go(to: .rules)
        case "checkin":
            AppLog.info("deep_link checkin")
            go(to: .checkIn)
        case "forget":
            AppLog.info("deep_link forget")
            if SessionStore.remove() {
                AppLog.info("session removed")
            }
            TripStore.erase()
            // With the options in force, so what configure set stays.
            reset(to: options)
        case "crash":
            AppLog.info("deep_link crash")
            fatalError("Lakeside demo crash (lakeside-demo://crash)")
        default:
            break
        }
    }

    /// Goes to a screen, signed in, without changing anything else.
    private func go(to screen: Screen) {
        generation += 1
        signInError = nil
        isSigningIn = false
        sheet = .details
        withAnimation(.smooth(duration: 0.35)) { self.screen = screen }
    }

    /// Your trip, as after a booking that succeeded: for `lakeside-demo://trip` and an opened
    /// notification.
    func showTrip() {
        generation += 1
        signInError = nil
        isSigningIn = false
        withAnimation(.smooth(duration: 0.35)) {
            screen = .listing
            sheet = .trip(code: BookingClient.defaultCode)
        }
    }

    // MARK: Signing in

    func signIn() {
        guard !isSigningIn else { return }
        signInError = nil
        let email = email.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard !email.isEmpty, !password.isEmpty else {
            signInError = "Enter your email and password."
            AppLog.error("sign_in failed reason=empty_fields")
            return
        }
        let accepted = email == Self.testEmail && password == Self.testPassword
        isSigningIn = true
        let generation = generation
        Task {
            try? await Task.sleep(for: .milliseconds(700))
            guard generation == self.generation else { return }
            isSigningIn = false
            if accepted {
                AppLog.info("sign_in ok")
                if options.remember, SessionStore.store(email) {
                    AppLog.info("session stored")
                }
                // Empties the form before it goes, so the system has no password to offer to
                // save: the Keychain entitlement would otherwise make it ask after every sign-in.
                self.email = ""
                self.password = ""
                try? await Task.sleep(for: .milliseconds(60))
                guard generation == self.generation else { return }
                withAnimation(.smooth(duration: 0.4)) {
                    sheet = .details
                    screen = .listing
                }
            } else {
                signInError = "Email or password is incorrect."
                AppLog.error("sign_in failed reason=wrong_credentials")
            }
        }
    }

    func signOut() {
        generation += 1
        email = ""
        password = ""
        signInError = nil
        isSigningIn = false
        if options.remember, SessionStore.remove() {
            AppLog.info("session removed")
        }
        withAnimation(.smooth(duration: 0.4)) { screen = .signIn }
    }

    // MARK: Moving around

    func openListing() {
        sheet = .details
        withAnimation(.smooth(duration: 0.35)) { screen = .listing }
    }

    func openRules() {
        withAnimation(.smooth(duration: 0.35)) { screen = .rules }
    }

    func openCheckIn() {
        withAnimation(.smooth(duration: 0.35)) { screen = .checkIn }
    }

    func goBack() {
        generation += 1
        withAnimation(.smooth(duration: 0.35)) { screen = .stays }
    }

    // MARK: The listing

    func toggleFavorite() {
        withAnimation(.snappy) { favorite.toggle() }
        AppLog.info("favorite \(favorite ? "saved" : "removed")")
    }

    /// Reserve, and Try again: with `-LakesideConfirm biometrics` asks for Face ID first, and
    /// books only once the person is confirmed.
    func reserve() {
        guard !sheet.isBusy else { return }
        guard options.confirm == .biometrics else {
            book()
            return
        }
        withAnimation(.snappy) { sheet = .confirming }
        AppLog.info("confirm start")
        let generation = generation
        let language = language
        Task {
            let failure = await BiometricConfirmation.confirm(
                reason: language("Confirm your booking"), cancelTitle: language("Cancel"))
            if let failure {
                AppLog.error("confirm failed reason=\(failure.rawValue)")
            } else {
                AppLog.info("confirm ok")
            }
            guard generation == self.generation, sheet == .confirming else { return }
            if let failure {
                withAnimation(.smooth(duration: 0.4)) { sheet = .notConfirmed(failure) }
            } else {
                book()
            }
        }
    }

    private func book() {
        withAnimation(.snappy) { sheet = .reserving }
        attempts += 1
        let attempt = attempts
        let options = options
        let generation = generation
        AppLog.info("reserve start attempt=\(attempt)")
        let started = ContinuousClock.now
        Task {
            let result = await BookingClient.book(options: options, attempt: attempt)
            let elapsed = ContinuousClock.now - started
            let milliseconds = elapsed.components.seconds * 1000 + elapsed.components.attoseconds / 1_000_000_000_000_000
            switch result {
            case .confirmed(let code):
                AppLog.info("reserve booked id=\(code) duration_ms=\(milliseconds)")
                if options.remember {
                    let count = TripStore.append(code: code)
                    AppLog.info("trips saved count=\(count)")
                    trips = TripStore.read()
                }
            case .rejected(let status):
                AppLog.error("reserve failed status=\(status.map(String.init) ?? "none") duration_ms=\(milliseconds)")
            case .offline:
                AppLog.error("reserve offline duration_ms=\(milliseconds)")
            }
            guard generation == self.generation else { return }
            withAnimation(.smooth(duration: 0.4)) { sheet = .outcome(result) }
        }
    }

    func viewTrip(code: String) {
        withAnimation(.smooth(duration: 0.35)) { sheet = .trip(code: code) }
    }

    func finishTrip() {
        withAnimation(.smooth(duration: 0.35)) { sheet = .details }
    }

    // MARK: Your trip

    func remind() {
        let language = language
        Task {
            guard await Reminders.requestPermission() else {
                reminder = .off
                return
            }
            await Reminders.schedule(language: language)
            reminder = .set
        }
    }
}
