package com.example.lakeside;

import android.content.Context;
import android.hardware.biometrics.BiometricManager;
import android.hardware.biometrics.BiometricPrompt;
import android.os.Build;
import android.os.CancellationSignal;

/**
 * Asks the person to confirm a booking with the device's biometrics (-LakesideConfirm biometrics),
 * with the framework's BiometricPrompt: biometrics only, no screen-lock fallback, and Cancel as
 * the prompt's button. The answer is one of three: confirmed, not confirmed (cancelled, or the
 * match failed until the prompt gave up), or unavailable (nothing enrolled, no sensor, no screen
 * lock).
 */
final class Confirmation {
    /** Why a confirmation did not succeed; the name is the log line's reason. */
    enum Failure { CANCELLED, FAILED, UNAVAILABLE }

    interface Answer {
        void confirmed();

        void notConfirmed(Failure failure);
    }

    /** The error of a press of the negative button; the framework does not publish its name. */
    private static final int ERROR_NEGATIVE_BUTTON = 13;

    private Confirmation() {}

    /**
     * Shows the prompt, or answers at once with UNAVAILABLE. The answer comes on the main thread;
     * cancelling the returned signal closes the prompt (the answer is then CANCELLED).
     */
    static CancellationSignal ask(Context context, Answer answer) {
        if (!available(context)) {
            answer.notConfirmed(Failure.UNAVAILABLE);
            return null;
        }
        BiometricPrompt.Builder builder = new BiometricPrompt.Builder(context)
            .setTitle(Texts.t("Confirm your booking"))
            .setNegativeButton(Texts.t("Cancel"), context.getMainExecutor(),
                (dialog, which) -> answer.notConfirmed(Failure.CANCELLED));
        if (Build.VERSION.SDK_INT >= 30) {
            builder.setAllowedAuthenticators(BiometricManager.Authenticators.BIOMETRIC_WEAK);
        }
        CancellationSignal signal = new CancellationSignal();
        builder.build().authenticate(signal, context.getMainExecutor(), new BiometricPrompt.AuthenticationCallback() {
            @Override
            public void onAuthenticationSucceeded(BiometricPrompt.AuthenticationResult result) {
                answer.confirmed();
            }

            @Override
            public void onAuthenticationError(int code, CharSequence message) {
                // The negative button answers through its own listener above.
                if (code == ERROR_NEGATIVE_BUTTON) return;
                answer.notConfirmed(failure(code));
            }

            // A single finger that does not match leaves the prompt up for another try, so
            // onAuthenticationFailed is not an answer; the prompt gives up with a lockout error.
        });
        return signal;
    }

    @SuppressWarnings("deprecation")
    private static boolean available(Context context) {
        BiometricManager manager = context.getSystemService(BiometricManager.class);
        if (manager == null) return false;
        int result = Build.VERSION.SDK_INT >= 30
            ? manager.canAuthenticate(BiometricManager.Authenticators.BIOMETRIC_WEAK)
            : manager.canAuthenticate();
        return result == BiometricManager.BIOMETRIC_SUCCESS;
    }

    private static Failure failure(int code) {
        switch (code) {
            case BiometricPrompt.BIOMETRIC_ERROR_USER_CANCELED:
            case BiometricPrompt.BIOMETRIC_ERROR_CANCELED:
                return Failure.CANCELLED;
            case BiometricPrompt.BIOMETRIC_ERROR_HW_UNAVAILABLE:
            case BiometricPrompt.BIOMETRIC_ERROR_HW_NOT_PRESENT:
            case BiometricPrompt.BIOMETRIC_ERROR_NO_BIOMETRICS:
            case BiometricPrompt.BIOMETRIC_ERROR_NO_DEVICE_CREDENTIAL:
            case BiometricPrompt.BIOMETRIC_ERROR_SECURITY_UPDATE_REQUIRED:
                return Failure.UNAVAILABLE;
            default:
                // Lockout after too many failed matches, a timeout, or another error.
                return Failure.FAILED;
        }
    }
}
