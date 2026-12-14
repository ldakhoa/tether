package com.example.lakeside;

import org.json.JSONException;
import org.json.JSONObject;

import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.net.HttpURLConnection;
import java.net.URL;
import java.nio.charset.StandardCharsets;
import java.util.Locale;

final class BookingClient {
    static final String DEFAULT_CODE = "LK-2048";

    /**
     * How Reserve ended. NOT_CONFIRMED and UNAVAILABLE come from -LakesideConfirm biometrics: the
     * person did not confirm, or the device has no biometrics to confirm with; nothing was sent.
     */
    enum Kind { CONFIRMED, REJECTED, OFFLINE, NOT_CONFIRMED, UNAVAILABLE }

    static final class Result {
        final Kind kind;
        final String code;
        final int status;

        Result(Kind kind, String code, int status) {
            this.kind = kind;
            this.code = code;
            this.status = status;
        }
    }

    private BookingClient() {}

    static Result book(DemoOptions options, int attempt) {
        if (options.scenario == DemoOptions.Scenario.OFFLINE && attempt == 1) {
            pause(900);
            return new Result(Kind.OFFLINE, null, 0);
        }
        if (options.server == null) {
            pause(options.scenario == DemoOptions.Scenario.SLOW ? 3000 : 800);
            return options.scenario == DemoOptions.Scenario.REJECT
                ? new Result(Kind.REJECTED, null, 0)
                : new Result(Kind.CONFIRMED, DEFAULT_CODE, 0);
        }
        HttpURLConnection connection = null;
        try {
            connection = (HttpURLConnection) new URL(options.server + "/bookings").openConnection();
            connection.setRequestMethod("POST");
            connection.setConnectTimeout(5000);
            connection.setReadTimeout(10000);
            connection.setDoOutput(true);
            connection.setRequestProperty("Content-Type", "application/json");
            connection.setRequestProperty("X-Lakeside-Platform", "android");
            connection.setRequestProperty("X-Lakeside-Scenario", options.scenario.name().toLowerCase(Locale.ROOT));
            connection.setRequestProperty("X-Lakeside-Attempt", String.valueOf(attempt));
            byte[] body = requestBody(attempt).getBytes(StandardCharsets.UTF_8);
            connection.setFixedLengthStreamingMode(body.length);
            try (OutputStream output = connection.getOutputStream()) {
                output.write(body);
            }
            int status = connection.getResponseCode();
            if (status < 200 || status >= 300) {
                drain(connection.getErrorStream());
                return new Result(Kind.REJECTED, null, status);
            }
            String response = drain(connection.getInputStream());
            String code = DEFAULT_CODE;
            try {
                code = new JSONObject(response).optString("id", DEFAULT_CODE);
            } catch (JSONException ignored) {
                code = DEFAULT_CODE;
            }
            return new Result(Kind.CONFIRMED, code, status);
        } catch (IOException | RuntimeException error) {
            return new Result(Kind.OFFLINE, null, 0);
        } finally {
            if (connection != null) connection.disconnect();
        }
    }

    private static String requestBody(int attempt) {
        try {
            return new JSONObject()
                .put("listingId", "lakeside-cabin")
                .put("checkIn", "2027-06-12")
                .put("checkOut", "2027-06-15")
                .put("guests", 2)
                .put("total", 384)
                .put("currency", "USD")
                .put("platform", "android")
                .put("attempt", attempt)
                .toString();
        } catch (JSONException error) {
            throw new IllegalStateException(error);
        }
    }

    private static String drain(InputStream stream) throws IOException {
        if (stream == null) return "";
        try (InputStream input = stream; ByteArrayOutputStream output = new ByteArrayOutputStream()) {
            byte[] buffer = new byte[4096];
            int count;
            while ((count = input.read(buffer)) != -1) output.write(buffer, 0, count);
            return output.toString(StandardCharsets.UTF_8.name());
        }
    }

    private static void pause(long milliseconds) {
        try {
            Thread.sleep(milliseconds);
        } catch (InterruptedException interrupted) {
            Thread.currentThread().interrupt();
        }
    }
}
