package com.example.lakeside;

import android.net.Uri;

import java.util.HashMap;
import java.util.Locale;
import java.util.Map;

final class DemoOptions {
    enum Scenario { SUCCESS, REJECT, OFFLINE, SLOW }

    enum Appearance { SYSTEM, LIGHT, DARK }

    /** Where a launch starts: -LakesideScreen start|stays|trip|rules. */
    enum StartScreen { START, STAYS, TRIP, RULES }

    /** The language of the app's texts: -LakesideLanguage system|en|ja. */
    enum Language { SYSTEM, EN, JA }

    /** What Reserve asks for before it books: -LakesideConfirm none|biometrics. */
    enum Confirm { NONE, BIOMETRICS }

    static final String[] PHOTOS = { "cabin", "lake" };

    boolean signedIn = false;
    Scenario scenario = Scenario.SUCCESS;
    String server = null;
    boolean favorite = false;
    Appearance appearance = Appearance.SYSTEM;
    boolean smallSaveButton = false;
    int photo = 1;
    StartScreen screen = StartScreen.START;
    boolean remember = false;
    boolean auditFaults = false;
    Language language = Language.SYSTEM;
    Confirm confirm = Confirm.NONE;

    DemoOptions copy() {
        DemoOptions copy = new DemoOptions();
        copy.signedIn = signedIn;
        copy.scenario = scenario;
        copy.server = server;
        copy.favorite = favorite;
        copy.appearance = appearance;
        copy.smallSaveButton = smallSaveButton;
        copy.photo = photo;
        copy.screen = screen;
        copy.remember = remember;
        copy.auditFaults = auditFaults;
        copy.language = language;
        copy.confirm = confirm;
        return copy;
    }

    static DemoOptions fromLaunchArguments(String[] arguments) {
        DemoOptions options = new DemoOptions();
        if (arguments == null) return options;
        Map<String, String> values = new HashMap<>();
        for (int index = 0; index < arguments.length; index++) {
            String argument = arguments[index];
            if (argument.startsWith("-Lakeside") && index + 1 < arguments.length) {
                values.put(argument.substring("-Lakeside".length()), arguments[index + 1]);
                index++;
            }
        }
        options.apply(values);
        return options;
    }

    void apply(Uri uri) {
        Map<String, String> values = new HashMap<>();
        for (String name : uri.getQueryParameterNames()) {
            String value = uri.getQueryParameter(name);
            values.put(name, value == null ? "" : value);
        }
        apply(values);
    }

    void apply(Map<String, String> values) {
        for (Map.Entry<String, String> entry : values.entrySet()) {
            String value = entry.getValue().trim();
            String lower = value.toLowerCase(Locale.ROOT);
            switch (entry.getKey().toLowerCase(Locale.ROOT)) {
                case "signedin":
                    signedIn = flag(lower, signedIn);
                    break;
                case "scenario":
                    for (Scenario candidate : Scenario.values()) {
                        if (candidate.name().toLowerCase(Locale.ROOT).equals(lower)) scenario = candidate;
                    }
                    break;
                case "server":
                    server = lower.isEmpty() || lower.equals("none") || lower.equals("off") ? null : stripSlash(value);
                    break;
                case "favorite":
                    favorite = flag(lower, favorite);
                    break;
                case "appearance":
                    for (Appearance candidate : Appearance.values()) {
                        if (candidate.name().toLowerCase(Locale.ROOT).equals(lower)) appearance = candidate;
                    }
                    break;
                case "smallsavebutton":
                    smallSaveButton = flag(lower, smallSaveButton);
                    break;
                case "photo":
                    for (int index = 0; index < PHOTOS.length; index++) {
                        if (PHOTOS[index].equals(lower)) photo = index;
                    }
                    break;
                case "screen":
                    for (StartScreen candidate : StartScreen.values()) {
                        if (candidate.name().toLowerCase(Locale.ROOT).equals(lower)) screen = candidate;
                    }
                    break;
                case "remember":
                    remember = flag(lower, remember);
                    break;
                case "auditfaults":
                    auditFaults = flag(lower, auditFaults);
                    break;
                case "language":
                    for (Language candidate : Language.values()) {
                        if (candidate.name().toLowerCase(Locale.ROOT).equals(lower)) language = candidate;
                    }
                    break;
                case "confirm":
                    for (Confirm candidate : Confirm.values()) {
                        if (candidate.name().toLowerCase(Locale.ROOT).equals(lower)) confirm = candidate;
                    }
                    break;
                default:
                    break;
            }
        }
    }

    /** Whether a launch with these options starts signed in (before any remembered session). */
    boolean startsSignedIn() {
        return signedIn || screen != StartScreen.START;
    }

    /**
     * The launch log line's settings: screen=… signedIn=… scenario=… server=… remember=…
     * language=…, where language is the one shown (en or ja), not the argument.
     */
    String describe(boolean signedInNow, String languageShown) {
        return "screen=" + screen.name().toLowerCase(Locale.ROOT)
            + " signedIn=" + (signedInNow ? "yes" : "no")
            + " scenario=" + scenario.name().toLowerCase(Locale.ROOT)
            + " server=" + (server == null ? "none" : server)
            + " remember=" + (remember ? "yes" : "no")
            + " language=" + languageShown;
    }

    private static boolean flag(String value, boolean fallback) {
        switch (value) {
            case "yes": case "true": case "1": case "on": return true;
            case "no": case "false": case "0": case "off": return false;
            default: return fallback;
        }
    }

    private static String stripSlash(String value) {
        String result = value;
        while (result.endsWith("/")) result = result.substring(0, result.length() - 1);
        return result;
    }
}
