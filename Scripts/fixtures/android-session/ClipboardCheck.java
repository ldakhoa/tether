package dev.tether.sessionprobe;

import java.util.UUID;

final class ClipboardCheck {
    interface Clip {
        boolean present();
        void put(String marker);
        boolean matches(String marker);
        void clear();
    }

    static String run(Clip clip, boolean seed) {
        if (clip.present()) return "unexpected";
        // A denied read can look empty. Require this very presence check to see a
        // known clip in the same focused activity before accepting the observation.
        String marker = UUID.randomUUID().toString();
        clip.put(marker);
        if (!clip.present()) return "unavailable";
        if (!clip.matches(marker)) return "mismatch";
        if (seed) return "round-trip";
        clip.clear();
        return clip.present() ? "mismatch" : "checked-empty";
    }
}
