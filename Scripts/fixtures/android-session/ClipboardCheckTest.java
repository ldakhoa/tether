package dev.tether.sessionprobe;

// Run on the build host with an in-memory fake. No Android or host clipboard access.
final class ClipboardCheckTest implements ClipboardCheck.Clip {
    private String item;
    private boolean reportsPresence = true;
    private boolean canRead = true;
    private boolean canClear = true;

    public boolean present() { return reportsPresence && item != null; }
    public void put(String marker) { item = marker; }
    public boolean matches(String marker) { return canRead && marker.equals(item); }
    public void clear() { if (canClear) item = null; }

    public static void main(String[] args) {
        ClipboardCheckTest clip = new ClipboardCheckTest();
        clip.check(false, "checked-empty");
        clip.check(true, "round-trip");
        clip.check(false, "unexpected");
        clip.reportsPresence = false;
        clip.canRead = false;
        clip.check(false, "unavailable");
        clip.canRead = true;
        clip.check(false, "unavailable");
        clip.reportsPresence = true;
        clip.clear();
        clip.canRead = false;
        clip.check(false, "mismatch");
        clip.clear();
        clip.canRead = true;
        clip.canClear = false;
        clip.check(false, "mismatch");
    }

    private void check(boolean seed, String expected) {
        if (!expected.equals(ClipboardCheck.run(this, seed))) throw new AssertionError(expected);
    }
}
