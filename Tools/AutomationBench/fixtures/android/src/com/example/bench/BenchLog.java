package com.example.bench;

import android.content.Context;

import java.io.File;
import java.io.FileWriter;
import java.io.IOException;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import java.util.TreeMap;

/**
 * The fixture's own record of what happened, one JSON object per line in {@code files/bench.events}
 * (read with {@code run-as}). The runner treats it as the ground truth for what an automation server
 * really did. It matches the iOS fixtures' log: {@code launch}, {@code tap} (with how many times the
 * control has fired), {@code state} and {@code screen}, each with a sequence number and the monotonic
 * clock in nanoseconds.
 */
final class BenchLog {
    private static File file;
    private static int sequence;
    private static final Map<String, Integer> counts = new HashMap<>();

    private BenchLog() {}

    static synchronized void open(Context context) {
        file = new File(context.getFilesDir(), "bench.events");
        sequence = 0;
        counts.clear();
    }

    static void launch() {
        write(new TreeMap<String, Object>(), "launch");
    }

    /** Records that a control's action fired and returns how many times it has now fired. */
    static synchronized int tap(String control) {
        int n = counts.containsKey(control) ? counts.get(control) + 1 : 1;
        counts.put(control, n);
        TreeMap<String, Object> fields = new TreeMap<>();
        fields.put("control", control);
        fields.put("n", n);
        write(fields, "tap");
        return n;
    }

    static void state(String control, Object... pairs) {
        TreeMap<String, Object> fields = new TreeMap<>();
        fields.put("control", control);
        for (int i = 0; i + 1 < pairs.length; i += 2) {
            fields.put((String) pairs[i], pairs[i + 1]);
        }
        write(fields, "state");
    }

    static void screen(String name) {
        TreeMap<String, Object> fields = new TreeMap<>();
        fields.put("name", name);
        write(fields, "screen");
    }

    private static synchronized void write(TreeMap<String, Object> fields, String event) {
        if (file == null) {
            return;
        }
        sequence += 1;
        fields.put("event", event);
        fields.put("seq", sequence);
        fields.put("t", System.nanoTime());
        StringBuilder line = new StringBuilder("{");
        boolean first = true;
        for (Map.Entry<String, Object> entry : fields.entrySet()) {
            if (!first) {
                line.append(',');
            }
            first = false;
            line.append(quote(entry.getKey())).append(':').append(value(entry.getValue()));
        }
        line.append("}\n");
        try (FileWriter writer = new FileWriter(file, true)) {
            writer.write(line.toString());
        } catch (IOException ignored) {
            // The run notices a missing event; there is nothing better to do here.
        }
    }

    private static String value(Object value) {
        if (value instanceof List) {
            StringBuilder out = new StringBuilder("[");
            for (Object item : (List<?>) value) {
                if (out.length() > 1) {
                    out.append(',');
                }
                out.append(value(item));
            }
            return out.append(']').toString();
        }
        if (value instanceof Number || value instanceof Boolean) {
            return value.toString();
        }
        return quote(String.valueOf(value));
    }

    private static String quote(String text) {
        StringBuilder out = new StringBuilder("\"");
        for (char c : text.toCharArray()) {
            switch (c) {
                case '"': out.append("\\\""); break;
                case '\\': out.append("\\\\"); break;
                case '\n': out.append("\\n"); break;
                default:
                    if (c < 0x20) {
                        out.append(String.format("\\u%04x", (int) c));
                    } else {
                        out.append(c);
                    }
            }
        }
        return out.append('"').toString();
    }
}
