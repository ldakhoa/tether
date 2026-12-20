package dev.tether.sessionprobe;

import android.app.Activity;
import android.app.Instrumentation;
import android.app.KeyguardManager;
import android.content.ClipData;
import android.content.ClipDescription;
import android.content.ClipboardManager;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.pm.PackageManager;
import android.os.Bundle;
import android.os.PersistableBundle;
import android.os.SystemClock;
import android.security.keystore.KeyGenParameterSpec;
import android.security.keystore.KeyProperties;
import android.util.Base64;
import android.webkit.CookieManager;
import java.nio.charset.StandardCharsets;
import java.security.KeyStore;
import java.security.MessageDigest;
import java.util.concurrent.atomic.AtomicReference;
import javax.crypto.KeyGenerator;
import javax.crypto.Mac;

// A synthetic local sign-in. The token lives in preferences and the
// signing key lives independently in Android Keystore under the app UID.
public final class SessionProbe extends Instrumentation {
    private static final String ALIAS = "fleet-test";
    private static final String STORE = "AndroidKeyStore";
    private static final String HMAC = KeyProperties.KEY_ALGORITHM_HMAC_SHA256;
    private String mode;
    private String clipboardMode;

    @Override public void onCreate(Bundle args) {
        mode = args.getString("mode");
        clipboardMode = args.getString("clipboard");
        start();
    }

    @Override public void onStart() {
        Bundle result = new Bundle();
        try {
            // Only inspect the app's permission state. Never access the sensors.
            Context app = getTargetContext();
            result.putBoolean("microphone", app.checkSelfPermission(android.Manifest.permission.RECORD_AUDIO)
                    == PackageManager.PERMISSION_GRANTED);
            result.putBoolean("location", app.checkSelfPermission(android.Manifest.permission.ACCESS_COARSE_LOCATION)
                    == PackageManager.PERMISSION_GRANTED);
            String session = check(mode);
            result.putString("session", session);
            result.putString("cookie", cookie(mode));
            if (clipboardMode != null) {
                boolean seed = "seed".equals(clipboardMode) && "inherited".equals(session);
                if (!"fresh".equals(mode) || !(seed || ("check".equals(clipboardMode) && "empty".equals(session)))) {
                    throw new IllegalArgumentException();
                }
                result.putString("clipboard", clipboard(app, seed));
            }
            finish(Activity.RESULT_OK, result);
        } catch (Exception e) {
            result.putString("failure", e.getClass().getSimpleName());
            finish(Activity.RESULT_CANCELED, result);
        }
    }

    public static final class ClipboardActivity extends Activity {}

    // Android restricts clipboard access to a focused app on an unlocked device.
    // A denied read can look empty, so check focus and lock state in the same UI task.
    private String clipboard(Context app, boolean seed) {
        Activity activity = startActivitySync(new Intent(app, ClipboardActivity.class)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
        try {
            ClipboardManager clipboard = activity.getSystemService(ClipboardManager.class);
            KeyguardManager keyguard = activity.getSystemService(KeyguardManager.class);
            AtomicReference<String> status = new AtomicReference<>();
            long deadline = SystemClock.uptimeMillis() + 5000;
            do {
                runOnMainSync(() -> {
                    try {
                        if (activity.hasWindowFocus() && !keyguard.isDeviceLocked()) {
                            status.set(checkClipboard(clipboard, seed));
                        }
                    } catch (RuntimeException e) {
                        status.set("unavailable");
                    }
                });
                if (status.get() != null) return status.get();
                SystemClock.sleep(50);
            } while (SystemClock.uptimeMillis() < deadline);
            return "unavailable";
        } finally {
            runOnMainSync(activity::finish);
        }
    }

    private String checkClipboard(ClipboardManager clipboard, boolean seed) {
        return ClipboardCheck.run(new ClipboardCheck.Clip() {
            public boolean present() { return clipboard.hasPrimaryClip(); }

            public void put(String marker) {
                ClipData clip = ClipData.newPlainText("", marker);
                PersistableBundle extras = new PersistableBundle();
                extras.putBoolean(ClipDescription.EXTRA_IS_SENSITIVE, true);
                clip.getDescription().setExtras(extras);
                clipboard.setPrimaryClip(clip);
            }

            public boolean matches(String marker) {
                ClipData item = clipboard.getPrimaryClip();
                CharSequence text = item != null && item.getItemCount() == 1 ? item.getItemAt(0).getText() : null;
                return text != null && marker.contentEquals(text);
            }

            public void clear() { clipboard.clearPrimaryClip(); }
        }, seed);
    }

    // Exercise the app WebView profile without loading a page or making a request.
    private String cookie(String mode) {
        CookieManager cookies = CookieManager.getInstance();
        String origin = "https://login.fleet.invalid/";
        String marker = "fleet_session=synthetic";
        if ("login".equals(mode)) {
            cookies.setCookie(origin, marker + "; Path=/; Secure; HttpOnly; Max-Age=3600");
            cookies.flush();
        }
        String header = cookies.getCookie(origin);
        if (header == null || header.isEmpty()) return "empty";
        return marker.equals(header) ? "authenticated" : "unexpected";
    }

    private String check(String mode) throws Exception {
        SharedPreferences prefs = getTargetContext().getSharedPreferences("login", Context.MODE_PRIVATE);
        KeyStore keys = KeyStore.getInstance(STORE);
        keys.load(null);
        if ("fresh".equals(mode)) {
            if (keys.containsAlias(ALIAS) || prefs.contains("token")) return "inherited";
            return "empty";
        }
        if ("login".equals(mode)) {
            KeyGenerator generator = KeyGenerator.getInstance(HMAC, STORE);
            generator.init(new KeyGenParameterSpec.Builder(ALIAS, KeyProperties.PURPOSE_SIGN)
                    .setDigests(KeyProperties.DIGEST_SHA256).build());
            generator.generateKey();
        } else if (!"resume".equals(mode)) {
            throw new IllegalArgumentException();
        }
        Mac signer = Mac.getInstance(HMAC);
        signer.init(keys.getKey(ALIAS, null));
        byte[] token = signer.doFinal("synthetic-account".getBytes(StandardCharsets.UTF_8));
        if ("login".equals(mode) && !prefs.edit()
                .putString("token", Base64.encodeToString(token, Base64.NO_WRAP)).commit()) {
            return "write-failed";
        }
        byte[] stored = Base64.decode(prefs.getString("token", ""), Base64.NO_WRAP);
        return MessageDigest.isEqual(token, stored) ? "authenticated" : "invalid";
    }
}
