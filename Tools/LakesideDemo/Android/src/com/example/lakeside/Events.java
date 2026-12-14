package com.example.lakeside;

import android.util.Log;

/**
 * The app's log: one line per event under the tag "Lakeside", the same text as the iOS app's, so
 * an agent reading logcat (or Tether's log stream) can follow what happened. README.md lists the
 * lines.
 */
final class Events {
    static final String TAG = "Lakeside";

    private Events() {}

    static void info(String line) {
        Log.i(TAG, line);
    }

    static void error(String line) {
        Log.e(TAG, line);
    }
}
