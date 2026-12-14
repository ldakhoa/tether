package com.example.lakeside;

import android.content.res.Configuration;

import java.text.NumberFormat;
import java.util.HashMap;
import java.util.Locale;
import java.util.Map;

/**
 * Lakeside's texts in English and Japanese. The app's code is written with the English texts,
 * which are also the keys of the Japanese table below; {@link #t} gives the text in the language
 * shown. The table is the one the iOS app uses, word for word.
 *
 * The language shown is Japanese when -LakesideLanguage is ja, or when it is system and the
 * app's configuration starts with Japanese (the device's first language, or Android 13's per-app
 * language); English otherwise.
 */
final class Texts {
    /** The Japanese locale, for drawing Han characters with Japanese glyphs. */
    static final Locale JAPANESE = Locale.JAPAN;

    private static final Map<String, String> JA = new HashMap<>();
    private static boolean systemJapanese;
    private static boolean japanese;

    private Texts() {}

    static {
        // The shared table (README.md).
        ja("Welcome back", "おかえりなさい");
        ja("Email", "メールアドレス");
        ja("Password", "パスワード");
        ja("Sign in", "サインイン");
        ja("Signing in…", "サインイン中…");
        ja("Email or password is incorrect.", "メールアドレスまたはパスワードが正しくありません。");
        ja("Enter your email and password.", "メールアドレスとパスワードを入力してください。");
        ja("Wooden cabin on a lake below the mountains", "山のふもとの湖に建つ木造のキャビン");
        ja("Rowing boat on a turquoise mountain lake", "ターコイズ色の山の湖に浮かぶ手こぎボート");
        ja("Back", "戻る");
        ja("Save to favorites", "お気に入りに保存");
        ja("Saved", "保存済み");
        ja("Not saved", "未保存");
        ja("Lakeside Cabin", "レイクサイド・キャビン");
        ja("Dolomites, Italy", "イタリア、ドロミテ");
        ja("Rated 4.9 out of 5", "5段階中4.9の評価");
        ja("Dates", "日程");
        ja("Jun 12 – 15", "6月12日〜15日");
        ja("Guests", "人数");
        ja("2 adults", "大人2名");
        ja("Total", "合計");
        ja("Reserve", "予約する");
        ja("Reserving…", "予約中…");
        ja("You’re booked!", "予約が完了しました");
        ja("View trip", "予約を見る");
        ja("Booking failed", "予約できませんでした");
        ja("We couldn’t confirm your stay.", "ご予約を確定できませんでした。");
        ja("Try again", "もう一度試す");
        ja("No connection", "接続できません");
        ja("We saved your details.", "入力内容は保存しました。");
        ja("Confirmed", "確定済み");
        ja("Your trip", "ご予約内容");
        ja("Confirmation", "予約番号");
        ja("Paid", "お支払い済み");
        ja("Done", "完了");
        ja("Remind me", "リマインドする");
        ja("Reminder set", "リマインダーを設定しました");
        ja("Notifications are off", "通知がオフです");
        ja("Show distance", "距離を表示");
        ja("Locating…", "現在地を確認中…");
        ja("You’re here", "到着しました");
        ja("Location is off", "位置情報がオフです");
        ja("Your stay is confirmed", "ご予約が確定しました");
        ja("Lakeside Cabin, Jun 12 – 15. Confirmation LK-2048.", "レイクサイド・キャビン、6月12日〜15日。予約番号 LK-2048。");
        ja("Trip reminders", "旅行のリマインダー");
        ja("Reminders about your stay.", "ご滞在に関するリマインダー。");
        ja("Stays", "滞在先");
        ja("One stay matches Jun 12 – 15 for 2 adults.", "6月12日〜15日、大人2名で1件の滞在先が見つかりました。");
        ja("$128 night · $384 total", "1泊 $128 · 合計 $384");
        ja("House rules", "ハウスルール");
        ja("Sign out", "サインアウト");
        ja("Confirming…", "確認中…");
        ja("Confirm your booking", "予約を確認");
        ja("Cancel", "キャンセル");
        ja("Not confirmed", "確認できませんでした");
        ja("We couldn’t confirm it’s you.", "ご本人であることを確認できませんでした。");
        ja("Biometrics are not set up on this device.", "このデバイスでは生体認証が設定されていません。");

        // Texts only the Android app shows, made from the table's words.
        ja("Lakeside Cabin · Jun 12 – 15", "レイクサイド・キャビン · 6月12日〜15日");
        ja("Lakeside Cabin · Dolomites, Italy", "レイクサイド・キャビン · イタリア、ドロミテ");
        ja("Dolomites, Italy · ★ 4.9", "イタリア、ドロミテ · ★ 4.9");
        ja("Lakeside Cabin, Dolomites, Italy, rated 4.9, $128 a night",
            "レイクサイド・キャビン、イタリア、ドロミテ、評価4.9、1泊 $128");
        ja(", saved", "、保存済み");
        ja(", booked, ", "、予約済み、");
    }

    private static void ja(String english, String japanese) {
        JA.put(english, japanese);
    }

    /** Reads the language of the app's configuration; called whenever the activity is created. */
    static void readSystem(Configuration configuration) {
        Locale first = configuration.getLocales().isEmpty() ? null : configuration.getLocales().get(0);
        systemJapanese = first != null && "ja".equals(first.getLanguage());
    }

    /** Sets the language shown from the options and the configuration last read. */
    static void use(DemoOptions.Language language) {
        switch (language) {
            case JA: japanese = true; break;
            case EN: japanese = false; break;
            default: japanese = systemJapanese; break;
        }
    }

    static boolean japanese() {
        return japanese;
    }

    /** "en" or "ja": the language shown, for the launch log line and the House rules page. */
    static String code() {
        return japanese ? "ja" : "en";
    }

    /** The text in the language shown. */
    static String t(String english) {
        if (!japanese) return english;
        String translated = JA.get(english);
        return translated == null ? english : translated;
    }

    /** "Photo N of M" */
    static String photo(int number, int count) {
        return japanese ? "写真 " + number + "/" + count : "Photo " + number + " of " + count;
    }

    /** "The server answered N." */
    static String serverAnswered(int status) {
        return japanese ? "サーバーが " + status + " を返しました。" : "The server answered " + status + ".";
    }

    /** "N km away" with the locale's digit grouping, or "You’re here" (0, under a kilometre). */
    static String distance(long kilometres) {
        if (kilometres == 0) return t("You’re here");
        String number = NumberFormat.getIntegerInstance(Locale.getDefault()).format(kilometres);
        return japanese ? number + " km先" : number + " km away";
    }

    /** "Booked, LK-2048" */
    static String booked(String id) {
        return (japanese ? "予約済み、" : "Booked, ") + id;
    }

    /** What separates a label from its value when both are read as one: ", " or "、". */
    static String pair(String label, String value) {
        return t(label) + (japanese ? "、" : ", ") + t(value);
    }

    /** The sentence ending after a photo's number: ". " or "。". */
    static String sentence() {
        return japanese ? "。" : ". ";
    }
}
