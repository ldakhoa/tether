package dev.tether.sessionprobe;

import android.app.Activity;
import android.app.Instrumentation;
import android.content.Context;
import android.content.SharedPreferences;
import android.content.pm.PackageManager;
import android.os.Bundle;
import android.security.keystore.KeyGenParameterSpec;
import android.security.keystore.KeyProperties;
import android.util.Base64;
import android.webkit.CookieManager;
import java.nio.charset.StandardCharsets;
import java.security.KeyStore;
import java.security.MessageDigest;
import javax.crypto.KeyGenerator;
import javax.crypto.Mac;

// A synthetic local sign-in. The token lives in preferences and the
// signing key lives independently in Android Keystore under the app UID.
public final class SessionProbe extends Instrumentation {
    private static final String ALIAS = "fleet-test";
    private static final String STORE = "AndroidKeyStore";
    private static final String HMAC = KeyProperties.KEY_ALGORITHM_HMAC_SHA256;

    @Override public void onCreate(Bundle args) {
        Bundle result = new Bundle();
        try {
            // Only inspect the app's permission state. Never access the sensors.
            Context app = getTargetContext();
            result.putBoolean("microphone", app.checkSelfPermission(android.Manifest.permission.RECORD_AUDIO)
                    == PackageManager.PERMISSION_GRANTED);
            result.putBoolean("location", app.checkSelfPermission(android.Manifest.permission.ACCESS_COARSE_LOCATION)
                    == PackageManager.PERMISSION_GRANTED);
            String mode = args.getString("mode");
            result.putString("session", check(mode));
            result.putString("cookie", cookie(mode));
            finish(Activity.RESULT_OK, result);
        } catch (Exception e) {
            result.putString("failure", e.getClass().getSimpleName());
            finish(Activity.RESULT_CANCELED, result);
        }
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
