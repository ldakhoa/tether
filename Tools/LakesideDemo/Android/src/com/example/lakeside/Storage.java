package com.example.lakeside;

import android.content.Context;
import android.content.SharedPreferences;

import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.ByteArrayOutputStream;
import java.nio.charset.StandardCharsets;
import java.text.SimpleDateFormat;
import java.util.Date;
import java.util.Locale;
import java.util.TimeZone;

/**
 * What Lakeside remembers with -LakesideRemember YES: the signed-in session in the
 * SharedPreferences file "lakeside" (key "session") and each booking in files/trips.json. Only
 * touched when remembering is on, or by lakeside-demo://forget.
 */
final class Storage {
    private static final String PREFERENCES = "lakeside";
    private static final String SESSION = "session";
    private static final String TRIPS = "trips.json";

    private final Context context;

    Storage(Context context) {
        this.context = context.getApplicationContext();
    }

    private SharedPreferences preferences() {
        return context.getSharedPreferences(PREFERENCES, Context.MODE_PRIVATE);
    }

    String session() {
        return preferences().getString(SESSION, null);
    }

    void storeSession(String email) {
        preferences().edit().putString(SESSION, email).commit();
    }

    void removeSession() {
        preferences().edit().remove(SESSION).commit();
    }

    private File tripsFile() {
        return new File(context.getFilesDir(), TRIPS);
    }

    /** The bookings in trips.json, oldest first; empty when there is no file or it is unreadable. */
    JSONArray trips() {
        File file = tripsFile();
        if (!file.isFile()) return new JSONArray();
        try (InputStream input = new FileInputStream(file); ByteArrayOutputStream output = new ByteArrayOutputStream()) {
            byte[] buffer = new byte[4096];
            int count;
            while ((count = input.read(buffer)) != -1) output.write(buffer, 0, count);
            return new JSONArray(output.toString(StandardCharsets.UTF_8.name()));
        } catch (IOException | JSONException error) {
            return new JSONArray();
        }
    }

    /** The id of the latest booking, or null. */
    String latestTripId() {
        JSONArray trips = trips();
        if (trips.length() == 0) return null;
        JSONObject last = trips.optJSONObject(trips.length() - 1);
        if (last == null) return null;
        String id = last.optString("id", "");
        return id.isEmpty() ? null : id;
    }

    /** Appends one booking and returns how many trips.json now holds. */
    int appendTrip(String id) throws IOException {
        JSONArray trips = trips();
        SimpleDateFormat format = new SimpleDateFormat("yyyy-MM-dd'T'HH:mm:ss'Z'", Locale.ROOT);
        format.setTimeZone(TimeZone.getTimeZone("UTC"));
        try {
            trips.put(new JSONObject()
                .put("id", id)
                .put("listing", "Lakeside Cabin")
                .put("dates", "Jun 12 – 15")
                .put("total", 384)
                .put("bookedAt", format.format(new Date())));
            byte[] bytes = (trips.toString(2) + "\n").getBytes(StandardCharsets.UTF_8);
            File file = tripsFile();
            File temporary = new File(file.getPath() + ".tmp");
            try (FileOutputStream output = new FileOutputStream(temporary)) {
                output.write(bytes);
                output.getFD().sync();
            }
            if (!temporary.renameTo(file)) throw new IOException("Could not replace " + file);
        } catch (JSONException error) {
            throw new IOException(error);
        }
        return trips.length();
    }

    void removeTrips() {
        File file = tripsFile();
        if (file.exists() && !file.delete()) Events.error("trips could not be removed");
    }
}
