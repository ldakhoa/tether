package com.example.lakeside;

import android.net.Uri;
import android.os.CancellationSignal;

import java.util.Locale;

final class DemoState {
    static final String TEST_EMAIL = "sam@example.com";
    static final String TEST_PASSWORD = "lakeside42";

    enum Screen { SIGN_IN, STAYS, LISTING, RULES }

    /** The listing's sheet: CONFIRMING while the biometric prompt of -LakesideConfirm is up. */
    enum Sheet { DETAILS, CONFIRMING, RESERVING, OUTCOME, TRIP }

    /** Your trip's Reminder row: Remind me, Reminder set or Notifications are off. */
    enum Reminder { IDLE, SET, OFF }

    /** Your trip's Distance row: Show distance, Locating…, the distance, or Location is off. */
    enum Locating { IDLE, LOCATING, SHOWN, OFF }

    /** What a lakeside-demo:// link asks of the activity. */
    enum Link { NONE, CHANGED, CRASH }

    private static DemoState shared;

    Storage storage;
    DemoOptions launchOptions = new DemoOptions();
    DemoOptions options = new DemoOptions();
    Screen screen = Screen.SIGN_IN;
    Sheet sheet = Sheet.DETAILS;
    BookingClient.Result outcome;
    String tripCode;
    boolean favorite;
    int photo = 1;
    String email = "";
    String password = "";
    String signInError;
    boolean signingIn;
    int attempts;
    int generation;
    Reminder reminder = Reminder.IDLE;
    Locating locating = Locating.IDLE;
    /** The kilometres the Distance row shows (0 is "You’re here"), or -1 before the first fix. */
    long shownKilometres = -1;
    /** Closes the biometric prompt that is up, if any. */
    CancellationSignal confirmation;
    /** The generation whose House rules page has been logged as loaded, so a rotation logs nothing. */
    int rulesLoggedGeneration = -1;
    /** The generation whose House rules were agreed to, so a rotation shows them agreed still. */
    int rulesAgreedGeneration = -1;

    static DemoState shared() {
        if (shared == null) shared = new DemoState();
        return shared;
    }

    boolean signedIn() {
        return screen != Screen.SIGN_IN;
    }

    void launch(DemoOptions options) {
        launchOptions = options.copy();
        reset(options);
        Events.info("launch " + options.describe(signedIn(), Texts.code()));
    }

    void reset(DemoOptions options) {
        cancelConfirmation();
        this.options = options.copy();
        Texts.use(options.language);
        generation++;
        boolean signedIn = options.startsSignedIn();
        if (!signedIn && options.remember && storage != null && storage.session() != null) {
            signedIn = true;
            Events.info("session restored");
        }
        screen = signedIn ? Screen.LISTING : Screen.SIGN_IN;
        sheet = Sheet.DETAILS;
        outcome = null;
        tripCode = null;
        favorite = options.favorite;
        photo = options.photo;
        email = "";
        password = "";
        signInError = null;
        signingIn = false;
        attempts = 0;
        reminder = Reminder.IDLE;
        locating = Locating.IDLE;
        shownKilometres = -1;
        switch (options.screen) {
            case STAYS: show(DemoOptions.StartScreen.STAYS); break;
            case TRIP: show(DemoOptions.StartScreen.TRIP); break;
            case RULES: show(DemoOptions.StartScreen.RULES); break;
            default: break;
        }
    }

    /** Goes to Stays, Your trip (as after a booking that succeeded) or House rules, signed in. */
    void show(DemoOptions.StartScreen target) {
        cancelConfirmation();
        generation++;
        signInError = null;
        signingIn = false;
        switch (target) {
            case STAYS:
                screen = Screen.STAYS;
                sheet = Sheet.DETAILS;
                break;
            case TRIP:
                screen = Screen.LISTING;
                sheet = Sheet.TRIP;
                if (tripCode == null) tripCode = BookingClient.DEFAULT_CODE;
                outcome = new BookingClient.Result(BookingClient.Kind.CONFIRMED, tripCode, 0);
                break;
            case RULES:
                screen = Screen.RULES;
                sheet = Sheet.DETAILS;
                break;
            default:
                screen = Screen.LISTING;
                sheet = Sheet.DETAILS;
                break;
        }
    }

    /** Closes a biometric prompt left up by a reset or a change of screen. */
    void cancelConfirmation() {
        CancellationSignal signal = confirmation;
        confirmation = null;
        if (signal != null) signal.cancel();
    }

    Link open(Uri uri) {
        if (uri == null || !"lakeside-demo".equalsIgnoreCase(uri.getScheme())) return Link.NONE;
        String host = uri.getHost() == null ? "" : uri.getHost().toLowerCase(Locale.ROOT);
        switch (host) {
            case "reset":
                Events.info("deep_link reset");
                reset(launchOptions);
                return Link.CHANGED;
            case "configure":
                Events.info("deep_link configure");
                DemoOptions updated = options.copy();
                updated.apply(uri);
                reset(updated);
                return Link.CHANGED;
            case "stays":
                Events.info("deep_link stays");
                show(DemoOptions.StartScreen.STAYS);
                return Link.CHANGED;
            case "trip":
                Events.info("deep_link trip");
                show(DemoOptions.StartScreen.TRIP);
                return Link.CHANGED;
            case "rules":
                Events.info("deep_link rules");
                show(DemoOptions.StartScreen.RULES);
                return Link.CHANGED;
            case "forget":
                Events.info("deep_link forget");
                if (storage != null) {
                    boolean hadSession = storage.session() != null;
                    storage.removeSession();
                    storage.removeTrips();
                    if (hadSession) Events.info("session removed");
                }
                reset(options);
                return Link.CHANGED;
            case "crash":
                Events.info("deep_link crash");
                return Link.CRASH;
            default:
                return Link.NONE;
        }
    }

    static boolean acceptsCredentials(String email, String password) {
        return TEST_EMAIL.equals(email.trim().toLowerCase(Locale.ROOT)) && TEST_PASSWORD.equals(password);
    }
}
